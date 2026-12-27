//! Which profile a run has when `--profile` names none. A profile says where code is sent, so one
//! is taken only where there is nothing to choose: the session that goes on has it on record, the
//! person named a default in their own file, or there is no other and its server is on this device.
//! A hosted service can cost money, so being the only one left is not enough for it. What an account
//! needs said of it on each run is never taken from any of these.

use std::path::Path;

use anyhow::ensure;
use codex_config::ProfileV2Name;
use codex_core_api::ThreadId;

/// Why a run has its profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// `--profile` named it.
    Named,
    /// The session that goes on began with it.
    Session(ThreadId),
    /// `default_profile` under `[skel]` in the home's own `config.toml`.
    Default,
    /// The home has no other, and its server is on this device.
    Only,
}

/// The profile of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub profile: ProfileV2Name,
    pub why: Why,
}

impl Taken {
    /// What to tell the person of a profile they did not name.
    pub fn told(&self, home: &Path) -> Option<String> {
        let why = match &self.why {
            Why::Named => return None,
            Why::Session(thread_id) => format!("session {thread_id} began with it"),
            Why::Default => format!("default_profile in {}", home.join("config.toml").display()),
            Why::Only => format!("the only one in {}", home.display()),
        };
        Some(format!("Profile {}: {why}", self.profile))
    }
}

/// What there is to choose from.
#[derive(Clone, Debug, Default)]
pub struct Known {
    /// What `--profile` says.
    pub named: Option<ProfileV2Name>,
    /// The session to go on with, and the profile on its record.
    pub recorded: Option<(ThreadId, String)>,
    /// `default_profile`, as the home's own `config.toml` has it.
    pub default: Option<String>,
    /// The profiles that have a file in the home.
    pub there: Vec<ProfileV2Name>,
    /// Whether there is only one and its server is on this device. False also where it was not
    /// looked at, because the session or the default names a profile.
    pub on_device: bool,
}

/// The profile of a run. `--profile` comes first, then the profile of the session that goes on,
/// then the default, then the only one if its server is on this device. A session whose profile has
/// no file any more is one whose profile was renamed: the others are tried, and the resume still
/// compares where it sends.
pub fn choose(known: Known, home: &Path) -> anyhow::Result<Taken> {
    let Known {
        named,
        recorded,
        default,
        there,
        on_device,
    } = known;
    if let Some(profile) = named {
        let why = Why::Named;
        return Ok(Taken { profile, why });
    }
    let find = |name: &str| there.iter().find(|own| own.as_str() == name).cloned();
    let mut gone = String::new();
    if let Some((thread_id, name)) = recorded {
        if let Some(profile) = find(&name) {
            let why = Why::Session(thread_id);
            return Ok(Taken { profile, why });
        }
        gone = format!(": session {thread_id} began with {name}, which has no file any more");
    }
    let config = home.join("config.toml");
    if let Some(name) = default {
        let Some(profile) = find(&name) else {
            anyhow::bail!(
                "default_profile in {} names {name}, which has no file{}",
                config.display(),
                crate::config::listed(&there, home)
            );
        };
        let why = Why::Default;
        return Ok(Taken { profile, why });
    }
    if let [profile] = there.as_slice() {
        ensure!(
            on_device,
            "--profile {profile} is required{gone}. The only profile in {} is for a hosted service, which has to be named. To go without the option, set default_profile = \"{profile}\" under [skel] in {}",
            home.display(),
            config.display()
        );
        let (profile, why) = (profile.clone(), Why::Only);
        return Ok(Taken { profile, why });
    }
    let hint = match there.is_empty() {
        true => String::new(),
        false => format!(
            ". To go without the option, set default_profile under [skel] in {}",
            config.display()
        ),
    };
    anyhow::bail!(
        "--profile NAME is required{gone}{}{hint}",
        crate::config::listed(&there, home)
    )
}

/// An account that is paid for as a plan, which the person has to say on each run that they looked
/// at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unconfirmed {
    Chatgpt,
    Claude,
}

impl std::fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Chatgpt => {
                "ChatGPT subscription-only billing requires --profile chatgpt --verified-chatgpt-account LABEL after checking https://chatgpt.com/settings/usage"
            }
            Self::Claude => {
                "--profile claude, and no other, also needs --verified-credits-disabled: check first, in Claude's settings under Usage, that usage credits are off"
            }
        })
    }
}

impl std::error::Error for Unconfirmed {}

/// Whether the command line says of the account of `profile` what a run with it needs said, and
/// says it of no other. Only the command line counts, however the profile was come by.
pub fn confirmed(
    profile: &str,
    credits_disabled: bool,
    chatgpt_account: bool,
) -> Result<(), Unconfirmed> {
    let chatgpt = profile == "chatgpt";
    if chatgpt != chatgpt_account || profile.eq_ignore_ascii_case("chatgpt") && !chatgpt {
        return Err(Unconfirmed::Chatgpt);
    }
    let claude = profile == "claude";
    if claude != credits_disabled || profile.eq_ignore_ascii_case("claude") && !claude {
        return Err(Unconfirmed::Claude);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/home/skel";

    fn names(names: &[&str]) -> Vec<ProfileV2Name> {
        names.iter().map(|name| name.parse().unwrap()).collect()
    }

    fn known(recorded: Option<&str>, default: Option<&str>, there: &[&str]) -> (Known, ThreadId) {
        let thread_id = ThreadId::new();
        let known = Known {
            named: None,
            recorded: recorded.map(|name| (thread_id, name.to_string())),
            default: default.map(str::to_string),
            there: names(there),
            on_device: there.len() == 1,
        };
        (known, thread_id)
    }

    /// As [`known`], where the one profile there is belongs to a hosted service.
    fn hosted(recorded: Option<&str>, default: Option<&str>, only: &str) -> (Known, ThreadId) {
        let (mut known, thread_id) = known(recorded, default, &[only]);
        known.on_device = false;
        (known, thread_id)
    }

    fn taken(known: Known) -> (String, Why) {
        let taken = choose(known, Path::new(HOME)).unwrap();
        (taken.profile.to_string(), taken.why)
    }

    fn refused(known: Known) -> String {
        choose(known, Path::new(HOME)).unwrap_err().to_string()
    }

    #[test]
    fn the_option_comes_before_everything_else() {
        let (mut known, _) = known(Some("b"), Some("c"), &["a", "b", "c"]);
        known.named = Some("a".parse().unwrap());
        assert_eq!(taken(known), ("a".into(), Why::Named));
        // One that has no file is for the start to complain of, as before.
        let named = Some("gone".parse().unwrap());
        let known = Known {
            named,
            ..Known::default()
        };
        let taken = choose(known, Path::new(HOME)).unwrap();
        assert_eq!(taken.profile.as_str(), "gone");
        assert_eq!(taken.told(Path::new(HOME)), None);
    }

    #[test]
    fn a_session_goes_on_with_the_profile_on_its_record() {
        let (known, thread_id) = known(Some("b"), Some("c"), &["a", "b", "c"]);
        let taken = choose(known, Path::new(HOME)).unwrap();
        assert_eq!(taken.profile.as_str(), "b");
        assert_eq!(taken.why, Why::Session(thread_id));
        assert_eq!(
            taken.told(Path::new(HOME)),
            Some(format!("Profile b: session {thread_id} began with it"))
        );
    }

    #[test]
    fn a_session_whose_profile_is_gone_takes_what_a_new_one_would() {
        let (renamed, _) = known(Some("old"), None, &["new"]);
        assert_eq!(taken(renamed), ("new".into(), Why::Only));
        let (renamed, _) = known(Some("old"), Some("b"), &["a", "b"]);
        assert_eq!(taken(renamed), ("b".into(), Why::Default));
        let (unknown, thread_id) = known(Some("old"), None, &["a", "b"]);
        assert_eq!(
            refused(unknown),
            format!(
                "--profile NAME is required: session {thread_id} began with old, which has no file any more. There are: a, b. To go without the option, set default_profile under [skel] in {HOME}/config.toml"
            )
        );
    }

    #[test]
    fn the_default_comes_before_the_only_one_and_has_to_be_there() {
        let (two, _) = known(None, Some("b"), &["a", "b"]);
        let taken = choose(two, Path::new(HOME)).unwrap();
        assert_eq!((taken.profile.as_str(), &taken.why), ("b", &Why::Default));
        assert_eq!(
            taken.told(Path::new(HOME)),
            Some(format!("Profile b: default_profile in {HOME}/config.toml"))
        );
        let (missing, _) = known(None, Some("c"), &["a"]);
        assert_eq!(
            refused(missing),
            format!(
                "default_profile in {HOME}/config.toml names c, which has no file. There are: a"
            )
        );
        // A name that no file can have is no profile either.
        let (odd, _) = known(None, Some("../a"), &["a"]);
        assert!(refused(odd).contains("names ../a, which has no file"));
    }

    #[test]
    fn the_only_profile_is_taken_and_one_of_several_is_not() {
        let (one, _) = known(None, None, &["plain"]);
        let taken = choose(one, Path::new(HOME)).unwrap();
        assert_eq!((taken.profile.as_str(), &taken.why), ("plain", &Why::Only));
        assert_eq!(
            taken.told(Path::new(HOME)),
            Some(format!("Profile plain: the only one in {HOME}"))
        );
        let (two, _) = known(None, None, &["a", "b"]);
        assert_eq!(
            refused(two),
            format!(
                "--profile NAME is required. There are: a, b. To go without the option, set default_profile under [skel] in {HOME}/config.toml"
            )
        );
        let (none, _) = known(None, None, &[]);
        let refused = refused(none);
        assert!(
            refused.starts_with("--profile NAME is required. A profile names the model"),
            "{refused}"
        );
        assert!(!refused.contains("default_profile"), "{refused}");
    }

    #[test]
    fn a_hosted_service_is_never_taken_for_being_the_only_one() {
        let ways = |name: &str| {
            format!(
                "The only profile in {HOME} is for a hosted service, which has to be named. To go without the option, set default_profile = \"{name}\" under [skel] in {HOME}/config.toml"
            )
        };
        // The plans are hosted services too, whatever the command line says of their account.
        for name in ["deepseek", "claude", "chatgpt"] {
            let (only, _) = hosted(None, None, name);
            assert_eq!(
                refused(only),
                format!("--profile {name} is required. {}", ways(name))
            );
            let (default, _) = hosted(None, Some(name), name);
            assert_eq!(taken(default), (name.into(), Why::Default));
            let (session, thread_id) = hosted(Some(name), None, name);
            assert_eq!(taken(session), (name.into(), Why::Session(thread_id)));
            let (mut named, _) = hosted(None, None, name);
            named.named = Some(name.parse().unwrap());
            assert_eq!(taken(named), (name.into(), Why::Named));
        }
        // A session of a profile that is gone does not make the one that is left its own.
        let (renamed, thread_id) = hosted(Some("local"), None, "deepseek");
        assert_eq!(
            refused(renamed),
            format!(
                "--profile deepseek is required: session {thread_id} began with local, which has no file any more. {}",
                ways("deepseek")
            )
        );
    }

    #[test]
    fn a_plan_is_confirmed_on_the_command_line_however_its_profile_was_come_by() {
        for name in ["claude", "chatgpt"] {
            let other = match name {
                "claude" => "chatgpt",
                _ => "claude",
            };
            let (session, _) = known(Some(name), None, &[name, "plain"]);
            let (default, _) = known(None, Some(name), &[name, "plain"]);
            let named = Known {
                named: Some(name.parse().unwrap()),
                ..Known::default()
            };
            for known in [session, default, named] {
                let taken = choose(known, Path::new(HOME)).unwrap();
                let profile = taken.profile.as_str();
                assert_eq!(profile, name);
                let (credits, account) = (name == "claude", name == "chatgpt");
                // Nothing but the option says it, and the other plan's option does not.
                assert!(confirmed(profile, false, false).is_err(), "{:?}", taken.why);
                assert!(confirmed(profile, !credits, !account).is_err());
                assert!(confirmed(profile, true, true).is_err());
                assert_eq!(confirmed(profile, credits, account), Ok(()));
                assert!(confirmed(other, credits, account).is_err());
            }
        }
        assert_eq!(confirmed("plain", false, false), Ok(()));
        assert_eq!(confirmed("plain", true, false), Err(Unconfirmed::Claude));
        assert_eq!(confirmed("plain", false, true), Err(Unconfirmed::Chatgpt));
        assert_eq!(confirmed("claude", false, false), Err(Unconfirmed::Claude));
        assert_eq!(
            confirmed("chatgpt", false, false),
            Err(Unconfirmed::Chatgpt)
        );
        // A name that only looks like one of them gets no session at all.
        assert_eq!(confirmed("Claude", true, false), Err(Unconfirmed::Claude));
        assert_eq!(confirmed("Claude", false, false), Err(Unconfirmed::Claude));
        assert_eq!(confirmed("ChatGPT", false, true), Err(Unconfirmed::Chatgpt));
        assert_eq!(
            confirmed("ChatGPT", false, false),
            Err(Unconfirmed::Chatgpt)
        );
    }
}
