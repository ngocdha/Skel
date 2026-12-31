//! `skel doctor`: whether what a session needs is in order, looked at without starting one. Nothing
//! is sent to a model, no key is sent anywhere, and a hosted service is not contacted at all.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use codex_config::ProfileV2Name;
use codex_config::TomlValue;
use codex_core_api::AbsolutePathBuf;
use codex_http_client::HttpClient;
use futures::future::join_all;

use crate::config;
use crate::config::Checked;
use crate::hygiene;
use crate::hygiene::Secrets;
use crate::servers;
use crate::servers::Model;
use crate::servers::Said;

/// How a check came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Ok,
    /// Worth a look, and a session starts all the same.
    Warning,
    /// Something will not work.
    Failed,
}

/// A check: how it came out, and what to do about it if it did not go well.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line(Mark, String);

fn ok(text: impl Into<String>) -> Line {
    Line(Mark::Ok, text.into())
}

fn warning(text: impl Into<String>) -> Line {
    Line(Mark::Warning, text.into())
}

fn failed(text: impl Into<String>) -> Line {
    Line(Mark::Failed, text.into())
}

/// Prints every check, and says whether none failed. With `only`, the server of that profile alone
/// is asked.
pub async fn run(home: &AbsolutePathBuf, only: Option<ProfileV2Name>) -> anyhow::Result<bool> {
    if let Some(profile) = &only {
        config::has_profile(home, profile)?;
    }
    let mut lines = vec![at_home(home)];
    let (settings, profiles) = settings(home).await;
    lines.extend(settings);
    lines.push(sandbox().await?);
    let wanted = profiles.into_iter().filter(|(name, _)| {
        let only = only.as_ref();
        only.is_none_or(|only| only == name)
    });
    let client = servers::client()?;
    let asked = wanted.map(|(name, own)| {
        let client = &client;
        async move { server(client, &name, &own).await }
    });
    lines.extend(join_all(asked).await.into_iter().flatten());
    let keys = hygiene::warnings(home);
    if keys.is_empty() {
        lines.push(ok("keys: none written into a settings file"));
    }
    lines.extend(keys.into_iter().map(warning));
    let asked = crate::extensions::Extensions::of(home).variables();
    lines.extend(variables(
        std::env::vars_os(),
        &config::named_keys(home),
        &asked,
    ));

    match std::io::stdout().write_all(shown(&lines, &Secrets::of(home)).as_bytes()) {
        // `skel doctor | head`
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => {}
        done => done?,
    }
    Ok(!lines.iter().any(|Line(mark, _)| *mark == Mark::Failed))
}

/// The checks as they are printed. What comes from a file or a server can hold a key or steer the
/// terminal.
fn shown(lines: &[Line], secrets: &Secrets) -> String {
    let row = |Line(mark, text): &Line| {
        let mark = match mark {
            Mark::Ok => "ok",
            Mark::Warning => "warning",
            Mark::Failed => "failed",
        };
        format!("{mark:<9}{}\n", skel_events::one_row(&secrets.hide(text)))
    };
    let mut text: String = lines.iter().map(row).collect();
    let count = |wanted: Mark| lines.iter().filter(|Line(mark, _)| *mark == wanted).count();
    text.push_str(&match (count(Mark::Failed), count(Mark::Warning)) {
        (0, 0) => "\nNo problems found.\n".to_string(),
        (0, warnings) => format!("\nNothing failed. Warnings: {warnings}.\n"),
        (failed, warnings) => format!("\nFailed: {failed}. Warnings: {warnings}.\n"),
    });
    text
}

/// The variables that commands do not get, for someone whose command misses one. An extension `asked`
/// for some of them.
fn variables(
    there: impl Iterator<Item = (OsString, OsString)>,
    keys: &BTreeSet<String>,
    asked: &BTreeSet<String>,
) -> Option<Line> {
    let names = there.filter_map(|(name, _)| name.into_string().ok());
    // The keys of models are kept whatever the settings say.
    let names =
        names.filter(|name| !config::CREDENTIALS.contains(&name.as_str()) && !keys.contains(name));
    let mut names: Vec<String> = names
        .filter(|name| config::is_secret_name(name) || asked.contains(name))
        .collect();
    names.sort();
    (!names.is_empty()).then(|| {
        ok(format!(
            "variables: Skel hides {} from commands, as they may hold secrets, except those that \
             commands_may_see under [skel] lists",
            names.join(", ")
        ))
    })
}

/// The home itself. Whoever can write there chooses where the next session sends code.
fn at_home(home: &Path) -> Line {
    let shown = home.display();
    if !home.is_dir() {
        return failed(format!(
            "home: {shown} is not a folder. skel init creates one"
        ));
    }
    let writes = hygiene::mode(home).map_or(0, |mode| mode & 0o022);
    if writes != 0 {
        return failed(format!(
            "home: the permissions of {shown} let other users write there, and so change where \
             Skel sends your code. Run: chmod go-w {}",
            skel_tui::quoted(&shown.to_string())
        ));
    }
    ok(format!("home: {shown}"))
}

/// Every settings file, and the profiles that a session could start with.
async fn settings(home: &AbsolutePathBuf) -> (Vec<Line>, Vec<(ProfileV2Name, Checked)>) {
    let mut lines = vec![];
    let mut broken = vec![];
    for file in hygiene::settings_files(home) {
        if let Err(why) = parses(&home.join(&file)) {
            lines.push(failed(format!(
                "{file}: {why}. Fix the file, or move it out of the Skel home"
            )));
            broken.push(file);
        }
    }
    let names = config::profile_names(home);
    // Every profile takes what it leaves out from there.
    const SHARED: &str = "config.toml";
    if !broken.iter().any(|file| file == SHARED) && home.join(SHARED).exists() {
        match config::default_profile(home).await {
            Err(err) => {
                lines.push(failed(format!("{SHARED}: {err:#}")));
                broken.push(SHARED.into());
            }
            Ok(Some(name)) if !names.iter().any(|own| own.as_str() == name) => {
                lines.push(failed(format!(
                    "{SHARED}: default_profile names {name}, which has no file{}",
                    config::listed(&names, home)
                )));
            }
            Ok(_) => lines.push(ok(SHARED)),
        }
    }
    if names.is_empty() {
        lines.push(failed(format!(
            "profiles: none yet{}",
            config::listed(&names, home)
        )));
    }
    let shared = broken.iter().any(|file| file == SHARED);
    let mut profiles = vec![];
    for name in names {
        let file = format!("{name}.{SHARED}");
        if broken.contains(&file) {
            continue;
        }
        if shared {
            lines.push(warning(format!(
                "{file}: not checked, because every profile also uses {SHARED}"
            )));
            continue;
        }
        match config::check(home, &name).await {
            Ok(own) => {
                lines.push(match &own.shared_key {
                    Some(shared) => warning(format!("{file}: {shared}")),
                    None => ok(file),
                });
                profiles.push((name, own));
            }
            Err(err) => {
                // The loader names the file with its whole path, before the line.
                let folder = format!("{}/", home.display());
                let why = format!("{err:#}").replace(&folder, "");
                lines.push(failed(match why.starts_with(&file) {
                    true => why,
                    false => format!("{file}: {why}"),
                }));
            }
        }
    }
    (lines, profiles)
}

/// Whether the file is TOML, and if not where it stops being that. The parser's own report also
/// shows the line, which can hold a key.
fn parses(path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("cannot be read: {err}"))?;
    let Err(err) = text.parse().map(TomlValue::Table) else {
        return Ok(());
    };
    let why = err.message().trim().replace('\n', ", ");
    let before = err.span().and_then(|span| text.get(..span.start));
    Err(match before {
        Some(before) => format!("line {}: {why}", before.matches('\n').count() + 1),
        None => why,
    })
}

/// What says how the sandbox can be put right on this Linux.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct System {
    /// `/etc/os-release`.
    about: String,
    has_bwrap: bool,
    /// Ubuntu lets only programs with an AppArmor profile make user namespaces.
    apparmor: bool,
    /// Debian's own switch for them is off.
    switched_off: bool,
    /// None may be made at all.
    none_allowed: bool,
}

#[cfg(target_os = "linux")]
impl System {
    fn now() -> Self {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        let is = |path: &str, value: &str| read(path).trim() == value;
        let search = std::env::var_os("PATH").unwrap_or_default();
        Self {
            about: read("/etc/os-release"),
            has_bwrap: std::env::split_paths(&search).any(|own| own.join("bwrap").is_file()),
            apparmor: is(
                "/proc/sys/kernel/apparmor_restrict_unprivileged_userns",
                "1",
            ),
            switched_off: is("/proc/sys/kernel/unprivileged_userns_clone", "0"),
            none_allowed: is("/proc/sys/user/max_user_namespaces", "0"),
        }
    }

    /// The command that repairs it, where it is known. The person runs it: Skel changes no system.
    fn repair(&self) -> Option<&'static str> {
        let field = |name: &str| {
            let own = self.about.lines().find_map(|line| line.strip_prefix(name));
            own.unwrap_or_default().trim_matches('"').to_owned()
        };
        let own = format!("{} {}", field("ID="), field("ID_LIKE="));
        let is = |name: &str| own.split_whitespace().any(|own| own == name);
        if !self.has_bwrap {
            return [
                ("debian", "sudo apt install bubblewrap"),
                ("ubuntu", "sudo apt install bubblewrap"),
                ("fedora", "sudo dnf install bubblewrap"),
                ("rhel", "sudo dnf install bubblewrap"),
                ("arch", "sudo pacman -S bubblewrap"),
                ("suse", "sudo zypper install bubblewrap"),
                ("opensuse", "sudo zypper install bubblewrap"),
                ("alpine", "sudo apk add bubblewrap"),
            ]
            .into_iter()
            .find_map(|(name, command)| is(name).then_some(command));
        }
        if self.switched_off {
            return Some(
                "echo kernel.unprivileged_userns_clone=1 | sudo tee /etc/sysctl.d/60-userns.conf && \
                 sudo sysctl --system",
            );
        }
        if self.none_allowed {
            return Some(
                "echo user.max_user_namespaces=15000 | sudo tee /etc/sysctl.d/60-userns.conf && sudo \
                 sysctl --system",
            );
        }
        (self.apparmor && is("ubuntu")).then_some(
            "sudo apt install apparmor-profiles && sudo install -m 0644 \
             /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo \
             apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict",
        )
    }
}

/// Whether commands can have their sandbox here, as far as that can be told without one.
#[cfg(target_os = "linux")]
async fn sandbox() -> anyhow::Result<Line> {
    use codex_protocol::models::PermissionProfile;
    let here = std::env::current_dir()?;
    // Any profile that needs a sandbox does for this: one that needs none is not looked at.
    let looked = tokio::task::spawn_blocking(move || {
        codex_sandboxing::system_bwrap_warning(&PermissionProfile::read_only(), &here)
    });
    Ok(match looked.await? {
        Some(why) => {
            let system = System::now();
            let repair = system.repair().map(|own| format!(" Run: {own}"));
            failed(format!("sandbox: {why}{}", repair.unwrap_or_default()))
        }
        None => ok("sandbox: bubblewrap is installed, and no known problem was found"),
    })
}

#[cfg(target_os = "macos")]
async fn sandbox() -> anyhow::Result<Line> {
    // The only one Skel takes, wherever PATH leads.
    const SEATBELT: &str = "/usr/bin/sandbox-exec";
    Ok(match Path::new(SEATBELT).is_file() {
        true => ok(format!("sandbox: {SEATBELT} is installed")),
        false => failed(format!(
            "sandbox: {SEATBELT} is missing, so commands cannot run in their sandbox. It is \
             normally part of macOS"
        )),
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn sandbox() -> anyhow::Result<Line> {
    Ok(warning("sandbox: not checked on this system"))
}

/// The server of the profile `name`. A hosted service is not contacted.
async fn server(client: &HttpClient, name: &str, own: &Checked) -> Vec<Line> {
    let mut lines = vec![];
    let settings = &own.settings;
    let id = settings.model_provider.as_deref().unwrap_or_default();
    let provider = settings.model_providers.get(id);
    let key = provider.and_then(|provider| provider.env_key.as_deref());
    let missing = config::missing_key(settings);
    if let Some(key) = &missing {
        lines.push(failed(format!(
            "{name}: the variable {key} is not set, and Skel does not start without it. Put the \
             provider's API key into it, in your terminal or in .env in the Skel home"
        )));
    }
    let base = provider.and_then(|provider| provider.base_url.as_deref());
    let base = base.filter(|base| own.self_hosted && config::self_hosted(base));
    let Some(base) = base else {
        if missing.is_none() {
            let key = key.map(|key| format!("{key} is set. "));
            lines.push(ok(format!(
                "{name}: {}{id} is a hosted service, which doctor does not contact, so the key or \
                 login was not tested",
                key.unwrap_or_default()
            )));
        }
        return lines;
    };
    let model = settings.model.as_deref().unwrap_or_default();
    let line = match servers::ask(client, base).await {
        Said::Silent(why) => failed(format!(
            "{name}: could not reach {base} ({why}). Start the server, or correct base_url in the \
             profile"
        )),
        Said::Strange(why) => warning(format!(
            "{name}: {base}/models did not return a list of models ({why}). Check base_url in the \
             profile, or wait if the server is still loading its model"
        )),
        Said::WantsKey if key.is_none() => warning(format!(
            "{name}: {base} requires an API key. In the profile, set env_key to the name of the \
             variable that holds it"
        )),
        Said::WantsKey => ok(format!(
            "{name}: {base} is running. It requires an API key, which doctor does not send, so the \
             model and its context window were not checked"
        )),
        Said::Models(models) => {
            let small = models.iter().find(|own| own.is(model));
            let small = small.and_then(|own| config::small(own.context?));
            let line = has_model(name, base, model, settings.model_context_window, &models);
            lines.push(line);
            lines.extend(small.map(|small| warning(format!("{name}: {small}"))));
            return lines;
        }
    };
    lines.push(line);
    lines
}

/// Compares what a profile says of its model with what the server at `base` does.
fn has_model(name: &str, base: &str, model: &str, window: Option<i64>, has: &[Model]) -> Line {
    let Some(own) = has.iter().find(|own| own.is(model)) else {
        return warning(match has {
            [] => format!("{name}: {base} has no models. Load {model} there"),
            _ => format!("{name}: {base} does not list {model}. It has {}", some(has)),
        });
    };
    let there = format!("{name}: {base} has {model}");
    match (own.context, window) {
        (Some(context), Some(window)) if context == window => {
            ok(format!("{there} with a context window of {context} tokens"))
        }
        (Some(context), Some(window)) => {
            let so = match window > context {
                true => "A long session can fail or lose its beginning",
                false => "Skel does not use the rest",
            };
            warning(format!(
                "{there} with a context window of {context} tokens, but the profile says {window}. \
                 {so}. Set model_context_window = {context}"
            ))
        }
        (Some(context), None) => warning(format!(
            "{there} with a context window of {context} tokens, but the profile sets none. Set \
             model_context_window = {context}"
        )),
        (None, _) if own.loaded == Some(false) => ok(format!(
            "{there}, but it is not loaded, so its context window was not checked"
        )),
        (None, _) => ok(format!(
            "{there}. The server does not report the size of the context window"
        )),
    }
}

/// The first few of `models`, by name.
fn some(models: &[Model]) -> String {
    const MOST: usize = 5;
    let names: Vec<&str> = models
        .iter()
        .take(MOST)
        .map(|own| own.id.as_str())
        .collect();
    let more = match models.len().saturating_sub(MOST) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    format!("{}{more}", names.join(", "))
}

#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
