//! The services that the desktop window offers, and the profile that it has written for each. The
//! known ones are the examples of `docs/skel`, as they are there.

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use codex_config::ProfileV2Name;
use codex_config::TomlValue;
use codex_config::config_toml::ConfigToml;
use codex_core::config::resolve_profile_v2_config_path;
use codex_core_api::AbsolutePathBuf;
use skel_events::window::Added;
use skel_events::window::NewProfile;
use skel_events::window::Service;

use crate::config;
use crate::init;

/// The services that none of `profiles` is for. There can always be another of [`Service::Other`].
pub fn offers(profiles: &[ConfigToml]) -> Vec<Service> {
    let there: Vec<Service> = profiles.iter().filter_map(service).collect();
    let mut all = vec![
        Service::ClaudeCode,
        Service::Chatgpt,
        Service::Antigravity,
        Service::Deepseek,
        Service::Openrouter,
        Service::Other,
    ];
    all.retain(|own| !there.contains(own));
    all
}

fn service(own: &ConfigToml) -> Option<Service> {
    match own.model_provider.as_deref()? {
        config::CLAUDE => return Some(Service::ClaudeCode),
        config::CHATGPT => return Some(Service::Chatgpt),
        config::ANTIGRAVITY => return Some(Service::Antigravity),
        _ => {}
    }
    let url = config::own_provider(own)?.base_url.as_deref()?;
    match url::Url::parse(url).ok()?.domain()? {
        "api.deepseek.com" => Some(Service::Deepseek),
        "openrouter.ai" => Some(Service::Openrouter),
        _ => None,
    }
}

/// Writes the profile that the window asks for beside those that are there. It is loaded as a session
/// would load it, and taken back if that fails.
pub async fn add(home: &AbsolutePathBuf, wanted: &NewProfile) -> Result<Added> {
    let known = |name: &str| init::free(home, name).map(|(name, _)| name);
    let (name, text) = match wanted.service {
        Service::ClaudeCode => (
            known("claude")?,
            include_str!("../../../docs/skel/claude.config.toml").to_string(),
        ),
        Service::Chatgpt => (
            known("chatgpt")?,
            include_str!("../../../docs/skel/chatgpt.config.toml").to_string(),
        ),
        Service::Antigravity => (
            known("antigravity")?,
            include_str!("../../../docs/skel/antigravity.config.toml").to_string(),
        ),
        Service::Deepseek => (
            known("deepseek")?,
            include_str!("../../../docs/skel/deepseek.config.toml").to_string(),
        ),
        Service::Openrouter => {
            let own = Custom {
                called: "OpenRouter",
                base: "https://openrouter.ai/api/v1",
                model: said(&wanted.model).context("Enter a model ID")?,
                chat: true,
                key: Some("OPENROUTER_API_KEY".into()),
                context: None,
            };
            (known("openrouter")?, own.text())
        }
        Service::Other => other(home, wanted).await?,
    };
    let path = resolve_profile_v2_config_path(home, &name).to_path_buf();
    init::write(home, &name, &path, &text, /*own*/ false).await?;
    Ok(Added::Profile {
        name: name.to_string(),
        notes: vec![],
    })
}

/// What the person wrote of a service that Skel has no example for.
async fn other(home: &AbsolutePathBuf, wanted: &NewProfile) -> Result<(ProfileV2Name, String)> {
    let called = said(&wanted.name).context("Enter a name")?;
    let name = called
        .parse::<ProfileV2Name>()
        .ok()
        .context("Use only letters, digits, - and _ in the name")?;
    ensure!(!is_there(home, &name), "A profile {name} already exists");
    let base = said(&wanted.url).context("Enter its address")?;
    let model = said(&wanted.model).context("Enter a model ID")?;
    let own_server = config::self_hosted(base);
    // Another service's key is never sent there: this variable is of this profile alone.
    let key = (!own_server || wanted.key).then(|| init::variable(&name, base));
    // Only a server of the person's own is asked, and only which models it has.
    let context = match own_server && !wanted.key {
        true => init::context(base, model).await,
        false => None,
    };
    let own = Custom {
        called,
        base,
        model,
        chat: wanted.chat,
        key,
        context,
    };
    Ok((name, own.text()))
}

fn said(own: &Option<String>) -> Option<&str> {
    own.as_deref().map(str::trim).filter(|own| !own.is_empty())
}

fn is_there(home: &AbsolutePathBuf, name: &ProfileV2Name) -> bool {
    let path = resolve_profile_v2_config_path(home, name).to_path_buf();
    // A link that leads nowhere is somebody's profile too.
    path.exists() || path.is_symlink()
}

struct Custom<'a> {
    called: &'a str,
    base: &'a str,
    model: &'a str,
    chat: bool,
    key: Option<String>,
    context: Option<i64>,
}

impl Custom<'_> {
    fn text(&self) -> String {
        let text = |value: &str| TomlValue::String(value.to_string()).to_string();
        let key = self.key.as_ref();
        let key = key.map(|own| format!("env_key = {}\n", text(own)));
        let window = match self.context {
            Some(own) => format!("model_context_window = {own}\n"),
            None => "# model_context_window = 32768\n".into(),
        };
        format!(
            "# Written by the desktop window. Skel sends your prompts and code to this address.\n\
             model = {model}\n\
             model_provider = \"service\"\n\
             # The model's context window. Set it if Skel does not know this model.\n\
             {window}\
             sandbox_mode = \"workspace-write\"\n\
             approval_policy = \"on-request\"\n\
             check_for_update_on_startup = false\n\
             \n\
             [model_providers.service]\n\
             name = {called}\n\
             base_url = {base}\n\
             {key}\
             wire_api = \"{wire}\"\n",
            model = text(self.model),
            called = text(self.called),
            base = text(self.base.trim_end_matches('/')),
            key = key.unwrap_or_default(),
            wire = if self.chat { "chat" } else { "responses" },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn added(home: &AbsolutePathBuf, wanted: &NewProfile) -> Result<String> {
        match add(home, wanted).await? {
            Added::Profile { name, .. } => Ok(name),
            Added::Refused { why } => anyhow::bail!("{why}"),
        }
    }

    async fn all(home: &AbsolutePathBuf) -> Result<Vec<ConfigToml>> {
        let mut all = vec![];
        for name in config::profile_names(home) {
            all.push(config::peek(home, &name).await?);
        }
        Ok(all)
    }

    #[tokio::test]
    async fn each_service_gets_a_profile_that_a_session_takes_and_is_offered_no_more() -> Result<()>
    {
        let folder = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(folder.path())?;
        assert_eq!(offers(&[]).len(), 6);
        for (service, name, key) in [
            (Service::ClaudeCode, "claude", None),
            (Service::Antigravity, "antigravity", None),
            (Service::Chatgpt, "chatgpt", None),
            (Service::Deepseek, "deepseek", Some("DEEPSEEK_API_KEY")),
            (
                Service::Openrouter,
                "openrouter",
                Some("OPENROUTER_API_KEY"),
            ),
        ] {
            let wanted = NewProfile {
                model: Some("deepseek/deepseek-v4.1-flash".into()),
                ..NewProfile::of(service)
            };
            assert_eq!(added(&home, &wanted).await?, name);
            let own = config::peek(&home, &name.parse()?).await?;
            let provider = config::own_provider(&own).context("no provider")?;
            assert_eq!(provider.env_key.as_deref(), key);
            assert!(!offers(&all(&home).await?).contains(&service), "{name}");
        }
        assert_eq!(offers(&all(&home).await?), [Service::Other]);
        // What is there is never written over.
        let again = NewProfile::of(Service::Deepseek);
        assert_eq!(added(&home, &again).await?, "deepseek-2");
        Ok(())
    }

    #[tokio::test]
    async fn another_service_has_a_key_of_its_own_and_only_an_address_that_skel_takes() -> Result<()>
    {
        let folder = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(folder.path())?;
        let own = |name: &str, url: &str| NewProfile {
            name: Some(name.into()),
            url: Some(url.into()),
            model: Some("a \"model\"".into()),
            chat: true,
            ..NewProfile::of(Service::Other)
        };
        add(&home, &own("my-host", "https://api.example.com/v1/")).await?;
        let made = config::peek(&home, &"my-host".parse()?).await?;
        assert_eq!(made.model.as_deref(), Some("a \"model\""));
        let provider = config::own_provider(&made).context("no provider")?;
        assert_eq!(provider.env_key.as_deref(), Some("SKEL_MY_HOST_KEY"));
        // One on this device needs none.
        add(&home, &own("here", "http://127.0.0.1:1/v1")).await?;
        let made = config::peek(&home, &"here".parse()?).await?;
        assert_eq!(
            config::own_provider(&made).and_then(|own| own.env_key.clone()),
            None
        );
        let before = std::fs::read_dir(folder.path())?.count();
        for (name, url) in [
            ("my-host", "https://api.example.com/v1"),
            ("../x", "https://api.example.com/v1"),
            ("", "https://api.example.com/v1"),
            ("a", ""),
            ("a", "http://api.example.com/v1"),
            ("a", "https://api.example.com/v1?key=1"),
        ] {
            assert!(add(&home, &own(name, url)).await.is_err(), "{name} {url}");
        }
        assert_eq!(std::fs::read_dir(folder.path())?.count(), before);
        Ok(())
    }
}
