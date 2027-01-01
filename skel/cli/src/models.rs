//! The models that a new session can have in the place of its profile's own, for the desktop window to
//! offer, and which one was picked for a session.
//!
//! A profile names a provider and one of its models. A session keeps the model that it began with, as
//! before, so what was picked is kept beside it and comes back when it is resumed. T3 Code lists the
//! models of each provider so. Here they come from Skel's own catalog, which asks nobody, and from a
//! server of the person's own.

use std::path::Path;
use std::path::PathBuf;

use codex_config::ProfileV2Name;
use codex_config::config_toml::ConfigToml;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::ThreadId;
use codex_model_provider_info::WireApi;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::ReasoningEffortPreset;
use skel_events::window::Model;

use crate::config;
use crate::init;
use crate::tui;

/// The folder in the home that has a file for each session whose model was picked, named after it.
pub const FOLDER: &str = "models";

/// The model that was picked for the session `thread`.
pub fn picked(home: &Path, thread: ThreadId) -> Option<String> {
    let own = std::fs::read_to_string(home.join(FOLDER).join(thread.to_string())).ok()?;
    let own = own.trim();
    (!own.is_empty()).then(|| own.to_owned())
}

/// Keeps that `model` was picked for the session `thread`. Without it the session could not be resumed.
pub fn keep(home: &Path, thread: ThreadId, model: &str) -> std::io::Result<()> {
    let folder: PathBuf = home.join(FOLDER);
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join(thread.to_string()), model)
}

/// What `profile` can run, its own model first.
pub async fn of(home: &AbsolutePathBuf, profile: &ProfileV2Name) -> anyhow::Result<Vec<Model>> {
    let settings = config::peek(home, profile).await?;
    let id = settings.model_provider.clone().unwrap_or_default();
    let provider = config::own_provider(&settings);
    let base = provider.and_then(|own| own.base_url.as_deref());
    let mut all = match base.filter(|base| config::self_hosted(base)) {
        // It says itself what it has. One that does not answer has the profile's own.
        Some(base) => init::models(base).await.unwrap_or_default(),
        None => listed(&id, base),
    };
    let own = settings.model.clone().unwrap_or_default();
    let mine = match all.iter().position(|model| model.id == own) {
        Some(at) => all.remove(at),
        None => Model {
            name: own.clone(),
            id: own,
            context: settings.model_context_window,
            efforts: vec![],
            effort: None,
        },
    };
    all.insert(0, mine);
    let first = settings.model_reasoning_effort.as_ref();
    for (at, model) in all.iter_mut().enumerate() {
        let (efforts, effort) = efforts(&settings, &id, &model.id, first.filter(|_| at == 0));
        (model.efforts, model.effort) = (efforts, effort);
    }
    Ok(all)
}

/// The models of the catalog that the provider `id` at `base` has.
fn listed(id: &str, base: Option<&str>) -> Vec<Model> {
    let catalog = codex_models_manager::bundled_models_response();
    let catalog = catalog.map(|own| own.models).unwrap_or_default();
    let popular = codex_models_manager::popular_models();
    let model = |id: &str, name: &str, context: Option<i64>| Model {
        id: id.into(),
        name: name.into(),
        context,
        efforts: vec![],
        effort: None,
    };
    // Those among the popular ones that go by such a name there.
    let called = |fits: &dyn Fn(&str) -> bool| {
        let all = popular.iter().filter_map(|(name, names, window)| {
            let own = names.iter().find(|own| fits(own))?;
            Some(model(own, name, Some(*window)))
        });
        all.collect::<Vec<_>>()
    };
    if id == config::CLAUDE {
        return called(&|own| codex_claude_code::protocol::is_model(own));
    }
    if id == config::ANTIGRAVITY {
        let all = codex_antigravity::MODELS.iter();
        return all
            .map(|(own, name)| model(own, name, Some(codex_antigravity::window(own))))
            .collect();
    }
    if id == config::CHATGPT {
        let all = catalog
            .iter()
            .filter(|own| own.slug.starts_with("gpt-") && own.visibility == ModelVisibility::List);
        return all
            .map(|own| model(&own.slug, &own.display_name, own.context_window))
            .collect();
    }
    let host = base.and_then(|base| url::Url::parse(base).ok());
    match host.as_ref().and_then(url::Url::domain) {
        Some("api.deepseek.com") => {
            let own =
                |own: &&codex_protocol::openai_models::ModelInfo| own.slug == "deepseek-flash";
            let all = catalog.iter().filter(own);
            let mut all: Vec<_> = all
                .map(|own| model(&own.slug, &own.display_name, own.context_window))
                .collect();
            all.extend(called(&|own| {
                own.starts_with("deepseek-") && !own.contains('/')
            }));
            all
        }
        // It names a maker first, in small letters.
        Some("openrouter.ai") => {
            let small = |own: &str| own.contains('/') && !own.contains(|c: char| c.is_uppercase());
            called(&small)
        }
        _ => vec![],
    }
}

/// The efforts that `model` takes there, and the one it begins with.
fn efforts(
    settings: &ConfigToml,
    id: &str,
    model: &str,
    own: Option<&ReasoningEffort>,
) -> (Vec<(String, String)>, Option<String>) {
    if [config::CLAUDE, config::ANTIGRAVITY].contains(&id) {
        let first = own.map(ToString::to_string);
        let first = first.unwrap_or_else(|| codex_claude_code::protocol::EFFORT.into());
        return (tui::plan_efforts(), Some(first));
    }
    // Over Chat Completions a server may refuse the field, so there the profile has to name one.
    let provider = config::own_provider(settings);
    let named = settings.model_reasoning_effort.is_some();
    if provider.is_none_or(|own| own.wire_api != WireApi::Responses && !named) {
        return (vec![], None);
    }
    let (levels, first) = levels(model);
    let first = own.cloned().or(first);
    let efforts = tui::offered(levels, own);
    let first = first.filter(|_| !efforts.is_empty());
    (efforts, first.map(|own| own.to_string()))
}

/// What the catalog says of the efforts of `model`: which there are, and which it begins with.
pub fn levels(model: &str) -> (Vec<ReasoningEffortPreset>, Option<ReasoningEffort>) {
    let catalog = codex_models_manager::bundled_models_response();
    let mut catalog = catalog
        .map(|own| own.models)
        .unwrap_or_default()
        .into_iter();
    catalog
        .find(|own| own.slug == model)
        .map(|own| (own.supported_reasoning_levels, own.default_reasoning_level))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn names(home: &AbsolutePathBuf, profile: &str) -> Vec<String> {
        let all = of(home, &profile.parse().unwrap()).await.unwrap();
        all.into_iter().map(|own| own.id).collect()
    }

    #[tokio::test]
    async fn each_provider_offers_its_own_models_and_the_profiles_first() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let write = |name: &str, text: &str| {
            std::fs::write(folder.path().join(format!("{name}.config.toml")), text)
        };
        write(
            "claude",
            include_str!("../../../docs/skel/claude.config.toml"),
        )?;
        write(
            "plan",
            include_str!("../../../docs/skel/chatgpt.config.toml"),
        )?;
        write(
            "deep",
            include_str!("../../../docs/skel/deepseek.config.toml"),
        )?;
        let own = |base: &str, wire: &str| {
            format!(
                "model = \"x/own\"\nmodel_provider = \"o\"\n[model_providers.o]\nname = \"O\"\n\
                 base_url = \"{base}\"\nwire_api = \"{wire}\"\n"
            )
        };
        write("router", &own("https://openrouter.ai/api/v1", "chat"))?;
        write("other", &own("https://api.example.com/v1", "responses"))?;
        // Nothing listens there.
        write("here", &own("http://127.0.0.1:1/v1", "responses"))?;
        let home = AbsolutePathBuf::from_absolute_path(folder.path())?;
        let claude = names(&home, "claude").await;
        assert_eq!(claude[0], "claude-haiku-5-5");
        assert!(claude.contains(&"claude-opus-5-6".into()) && claude.len() > 3);
        assert!(claude.iter().all(|own| own.starts_with("claude-")));
        let plan = names(&home, "plan").await;
        assert_eq!(plan[0], "gpt-5.6-luna");
        assert!(plan.iter().all(|own| own.starts_with("gpt-")));
        assert!(!plan.iter().any(|own| own.contains("daybreak")));
        assert_eq!(names(&home, "deep").await[0], "deepseek-flash");
        let router = names(&home, "router").await;
        assert_eq!(router[0], "x/own");
        assert!(router.contains(&"anthropic/claude-opus-5.6".into()));
        assert!(router.iter().all(|own| own.contains('/')));
        assert_eq!(names(&home, "other").await, ["x/own"]);
        assert_eq!(names(&home, "here").await, ["x/own"]);
        // The efforts are the model's own, and the profile's is where its model begins.
        let all = of(&home, &"plan".parse()?).await?;
        assert_eq!(all[0].effort.as_deref(), Some("low"));
        let has = |own: &Model, effort: &str| own.efforts.iter().any(|(own, _)| own == effort);
        assert!(has(&all[0], "max") && !has(&all[1], "ultra"));
        let all = of(&home, &"router".parse()?).await?;
        assert!(
            all.iter()
                .all(|own| own.efforts.is_empty() && own.effort.is_none())
        );
        let named = format!(
            "model_reasoning_effort = \"high\"\n{}",
            own("https://openrouter.ai/api/v1", "chat")
        );
        write("named", &named)?;
        let all = of(&home, &"named".parse()?).await?;
        assert_eq!(all[0].effort.as_deref(), Some("high"));
        assert!(has(&all[0], "low") && has(&all[0], "high"));
        let all = of(&home, &"claude".parse()?).await?;
        assert!(
            all.iter()
                .all(|own| own.effort.as_deref() == Some("medium"))
        );
        Ok(())
    }

    #[test]
    fn what_was_picked_is_kept_for_its_session() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let (one, other) = (ThreadId::new(), ThreadId::new());
        assert_eq!(picked(home.path(), one), None);
        keep(home.path(), one, "m/x")?;
        assert_eq!(picked(home.path(), one).as_deref(), Some("m/x"));
        assert_eq!(picked(home.path(), other), None);
        Ok(())
    }
}
