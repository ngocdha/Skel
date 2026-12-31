//! `skel init`: a profile for a model server that runs already, so that nobody has to copy an example
//! and look up what the server has loaded. It asks servers on this device, or the one `--url` names
//! on this device or the person's own network, and no other. It never has a model answer.
//!
//! What it writes is loaded again as a session would load it, and taken back if that fails.

use std::fmt::Write as _;
use std::io::BufRead;
use std::io::IsTerminal;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use codex_config::ProfileV2Name;
use codex_config::TomlValue;
use codex_core::config::resolve_profile_v2_config_path;
use codex_core_api::AbsolutePathBuf;
use codex_http_client::HttpClient;
use futures::future::join_all;
use skel_events::window::Add;
use skel_events::window::Added;
use skel_events::window::Offer;
use skel_events::window::Server;

use crate::config;
use crate::hygiene;
use crate::hygiene::Secrets;
use crate::servers;
use crate::servers::Model;
use crate::servers::Said;
use crate::servers::Wire;

/// The port each kind of server takes unless it is told another.
const PORTS: [(u16, &str); 5] = [
    (8080, "llama.cpp"),
    (11434, "Ollama"),
    (1234, "LM Studio"),
    (8000, "vLLM"),
    (STUDIO, "Unsloth Studio"),
];
const STUDIO: u16 = 8888;

/// What the command line says.
pub struct Wanted {
    pub profile: Option<ProfileV2Name>,
    pub url: Option<String>,
    pub model: Option<String>,
    pub force: bool,
}

/// A model on a server, for a profile to name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Choice {
    base: String,
    model: Model,
    /// The server wants a key, so the person named the model and nobody checked it.
    key: bool,
}

impl Choice {
    /// The options that pick this one.
    fn options(&self) -> String {
        let quoted = skel_tui::quoted;
        format!("--url {} --model {}", self.base, quoted(&self.model.id))
    }
}

pub async fn run(home: &AbsolutePathBuf, wanted: Wanted) -> anyhow::Result<()> {
    let profile = match wanted.profile {
        Some(profile) => profile,
        None => "local".parse()?,
    };
    let path = resolve_profile_v2_config_path(home, &profile).to_path_buf();
    // A link that leads nowhere is somebody's profile too.
    let there = path.exists() || path.is_symlink();
    ensure!(
        wanted.force || !there,
        "{} already exists. Use --force to replace it and keep the old one beside it, or --profile \
         NAME to write another",
        path.display()
    );
    let client = servers::client()?;
    let found = match &wanted.url {
        Some(url) => vec![named(&client, url).await?],
        None => ask(&client, &usual()).await,
    };
    let mut choices = choices(&found, wanted.model.as_deref())?;
    let choice = if choices.len() == 1 {
        choices.remove(0)
    } else {
        ensure!(
            std::io::stdin().is_terminal(),
            "there is more than one model. {}",
            several(&choices)
        );
        let (mut keys, mut screen) = (std::io::stdin().lock(), std::io::stdout());
        pick(choices, &mut keys, &mut screen)?
    };
    // While its key is missing, a server does not say which API it has either.
    let wire = match choice.key {
        true => Wire::Unknown,
        false => servers::wire(&client, &choice.base).await,
    };
    ensure!(
        wire != Wire::Neither,
        "{} has neither the Responses API nor Chat Completions, and Skel needs one of them",
        choice.base
    );
    let env_key = choice.key.then(|| variable(&profile, &choice.base));
    let text = profile_text(&choice, wire, env_key.as_deref());
    let old = write(home, &profile, &path, &text, /*own*/ true).await?;

    let mut said = format!(
        "Wrote {} for {} at {}\n",
        path.display(),
        choice.model.id,
        choice.base
    );
    for note in notes(&choice, wire, env_key.as_deref(), old.as_deref()) {
        writeln!(said, "{note}")?;
    }
    for warning in hygiene::warnings(home) {
        writeln!(said, "warning: {warning}")?;
    }
    let named = skel_events::named(profile.as_str());
    writeln!(said, "\nNext:\n  skel doctor {named}\n  skel {named}")?;
    match std::io::stdout().write_all(skel_events::printable(&said).as_bytes()) {
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        done => Ok(done?),
    }
}

/// The most models of one server that the desktop window offers.
const OFFERED: usize = 20;

/// The model servers that run on this device, for the desktop window.
pub async fn search() -> anyhow::Result<Vec<Server>> {
    let client = servers::client()?;
    Ok(offers(ask(&client, &usual()).await))
}

fn offers(found: Vec<(String, Said)>) -> Vec<Server> {
    let servers = found.into_iter().filter_map(|(base, said)| {
        let kind = PORTS.iter().find(|(own, _)| Some(*own) == port(&base));
        let own = Server {
            name: kind.map_or("Model server", |(_, name)| name).into(),
            wants_key: said == Said::WantsKey,
            base: base.clone(),
            models: vec![],
        };
        match said {
            Said::WantsKey => Some(own),
            // One that has nothing to choose is still told of: the person may load a model.
            Said::Models(_) => {
                let models = choices(&[(base, said)], None).unwrap_or_default();
                let models = models.into_iter().take(OFFERED).map(|own| Offer {
                    id: own.model.id,
                    loaded: own.model.loaded,
                    context: own.model.context,
                });
                let models = models.collect();
                Some(Server { models, ..own })
            }
            Said::Strange(_) | Said::Silent(_) => None,
        }
    });
    servers.collect()
}

/// Writes a profile for what the person chose in the desktop window, by the same rules as `skel init`
/// and under a name that no other has.
pub async fn add(home: &AbsolutePathBuf, wanted: &Add) -> Added {
    let added = match wanted {
        Add::Local { base, model } => add_local(home, base, model).await,
        Add::Service(wanted) => crate::services::add(home, wanted).await,
    };
    added.unwrap_or_else(|err| Added::Refused {
        why: format!("{err:#}"),
    })
}

async fn add_local(home: &AbsolutePathBuf, base: &str, model: &str) -> anyhow::Result<Added> {
    let client = servers::client()?;
    // It may have gone, or have another model by now.
    let found = [named(&client, base).await?];
    let choice = choices(&found, Some(model))?.remove(0);
    ensure!(
        !choice.key,
        "{base} now requires an API key. To write a profile for it, run this in a terminal: \
         skel init --url {base} --model ID"
    );
    let wire = servers::wire(&client, &choice.base).await;
    ensure!(
        wire != Wire::Neither,
        "{} has neither the Responses API nor Chat Completions, and Skel needs one of them",
        choice.base
    );
    let (profile, path) = free(home, "local")?;
    let text = profile_text(&choice, wire, None);
    write(home, &profile, &path, &text, /*own*/ true).await?;
    Ok(Added::Profile {
        name: profile.to_string(),
        notes: notes(&choice, wire, None, None),
    })
}

/// A profile that is not there yet: `name`, or the same with a number.
pub fn free(home: &AbsolutePathBuf, name: &str) -> anyhow::Result<(ProfileV2Name, PathBuf)> {
    let numbered = (2..100).map(|nth| format!("{name}-{nth}"));
    for name in std::iter::once(name.to_owned()).chain(numbered) {
        let profile: ProfileV2Name = name.parse()?;
        let path = resolve_profile_v2_config_path(home, &profile).to_path_buf();
        // A link that leads nowhere is somebody's profile too.
        if !path.exists() && !path.is_symlink() {
            return Ok((profile, path));
        }
    }
    bail!("there are already 100 profiles called {name}")
}

/// The addresses that a server on this device has unless it is told another.
fn usual() -> Vec<String> {
    let base = |(port, _)| format!("http://127.0.0.1:{port}/v1");
    PORTS.map(base).to_vec()
}

/// Asks all of `bases` at once.
async fn ask(client: &HttpClient, bases: &[String]) -> Vec<(String, Said)> {
    let asked = bases
        .iter()
        .map(|base| async move { (base.clone(), servers::ask(client, base).await) });
    join_all(asked).await
}

/// Asks the server that `--url` names. Without a path that is `/v1`, where nearly every server has
/// its API, or else the address as it is.
async fn named(client: &HttpClient, url: &str) -> anyhow::Result<(String, Said)> {
    // The address is not said back, since it can hold a password.
    ensure!(
        config::self_hosted(url),
        "--url takes the address of a server on this machine or your network, such as \
         http://127.0.0.1:8080. For your network, use its IP address, with http:// or https://. \
         The address needs a port other than 80 for http or 443 for https. Leave out user names, \
         queries, /responses and /chat/completions. For a hosted service, write the profile \
         yourself: see docs/skel/routes.md in Skel's source"
    );
    let url = url.trim_end_matches('/');
    let bare = url::Url::parse(url).is_ok_and(|url| url.path() == "/");
    let bases = match bare {
        true => vec![format!("{url}/v1"), url.to_string()],
        false => vec![url.to_string()],
    };
    let mut asked = ask(client, &bases).await;
    let answers = |(_, said): &(String, Said)| matches!(said, Said::Models(_) | Said::WantsKey);
    let first = asked.iter().position(answers).unwrap_or(0);
    let (base, said) = asked.swap_remove(first);
    match said {
        Said::Silent(why) => {
            bail!("could not reach {base} ({why}). Check that the server is running")
        }
        Said::Strange(why) => bail!(
            "{base}/models did not return a list of models ({why}). If the server is still loading \
             its model, wait and try again. Otherwise check the address"
        ),
        said => Ok((base, said)),
    }
}

/// The models that the person's own server at `base` has.
pub async fn models(base: &str) -> anyhow::Result<Vec<skel_events::window::Model>> {
    let found = [named(&servers::client()?, base).await?];
    if found[0].1 == Said::WantsKey {
        return Ok(vec![]);
    }
    let all = choices(&found, None)?.into_iter().take(OFFERED);
    Ok(all
        .map(|own| skel_events::window::Model {
            name: own.model.id.clone(),
            id: own.model.id,
            context: own.model.context,
            efforts: vec![],
            effort: None,
        })
        .collect())
}

/// The context that the person's own server at `base` runs `model` with, where it says so.
pub async fn context(base: &str, model: &str) -> Option<i64> {
    let client = servers::client().ok()?;
    let (_, said) = named(&client, base).await.ok()?;
    let Said::Models(models) = said else {
        return None;
    };
    let own = models.into_iter().find(|own| own.is(model))?;
    own.context
}

/// What a profile could name of what was `found`: the models called `model`, or without that the
/// ones that are loaded, or else all of them. Never nothing.
fn choices(found: &[(String, Said)], model: Option<&str>) -> anyhow::Result<Vec<Choice>> {
    let mut all = vec![];
    let mut locked = vec![];
    let mut empty = vec![];
    for (base, said) in found {
        match said {
            Said::WantsKey => locked.push(base),
            Said::Models(models) if models.is_empty() => empty.push(base),
            Said::Models(models) => all.extend(models.iter().map(|model| Choice {
                base: base.clone(),
                model: model.clone(),
                key: false,
            })),
            Said::Strange(_) | Said::Silent(_) => {}
        }
    }
    // A session refuses these on such a server, since they send code to a hosted service.
    let (cloud, all): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|own: &Choice| config::cloud_alias(&own.model.id));
    if let Some(model) = model {
        ensure!(
            !config::cloud_alias(model),
            "{model} runs at a hosted service, which Skel does not allow through your own server. \
             Choose a model that runs on the server itself"
        );
        let named: Vec<Choice> = all
            .iter()
            .filter(|own| own.model.is(model))
            .cloned()
            .collect();
        if !named.is_empty() {
            return Ok(named);
        }
        // One that does not say what it has is taken at the person's word, unless another does say.
        if let ([base], true) = (locked.as_slice(), all.is_empty()) {
            return Ok(vec![Choice {
                base: base.to_string(),
                model: Model {
                    id: model.to_string(),
                    ..Model::default()
                },
                key: true,
            }]);
        }
        ensure!(
            all.is_empty(),
            "could not find {model} on any server. {}",
            several(&all)
        );
    }
    let loaded: Vec<Choice> = all
        .iter()
        .filter(|own| own.model.loaded != Some(false))
        .cloned()
        .collect();
    let left = if loaded.is_empty() { all } else { loaded };
    if !left.is_empty() {
        return Ok(left);
    }
    if let Some(base) = locked.first() {
        let studio = match port(base) == Some(STUDIO) {
            true => ". For Unsloth Studio, see docs/skel/studio.md in Skel's source",
            false => "",
        };
        bail!(
            "{base} requires an API key. skel init does not send one, so it cannot see which model \
             is loaded. Name it yourself, with --url {base} --model ID{studio}"
        );
    }
    if let Some(own) = cloud.first() {
        bail!(
            "{} has only cloud models, which run at a hosted service. Load one that runs on the \
             server itself",
            own.base
        );
    }
    if let Some(base) = empty.first() {
        bail!("{base} has no models. Load one first");
    }
    let tried = PORTS.map(|(port, name)| format!("{port} ({name})"));
    bail!(
        "could not find a model server that is ready on this machine. Skel tried 127.0.0.1 on \
         ports {}. Start a server and wait until its model is loaded, or give its address: \
         skel init --url http://127.0.0.1:PORT",
        tried.join(", ")
    )
}

/// The choices, each with the options that pick it.
fn several(choices: &[Choice]) -> String {
    let mut text = "Choose one by adding its options to skel init:".to_string();
    for own in choices {
        text.push_str(&format!("\n  {}", own.options()));
    }
    text
}

/// Asks which one it is to be. Nothing typed is no answer, so there is none that a stray return
/// takes.
fn pick(
    mut choices: Vec<Choice>,
    keys: &mut impl BufRead,
    screen: &mut impl Write,
) -> anyhow::Result<Choice> {
    let mut text = "Which model should the profile use?\n".to_string();
    for (nth, own) in choices.iter().enumerate() {
        let state = match (own.model.loaded, own.model.context) {
            (Some(false), _) => ", not loaded".to_string(),
            (_, Some(context)) => format!(", {context} tokens"),
            _ => String::new(),
        };
        let (id, base) = (&own.model.id, &own.base);
        writeln!(text, "{:>3}. {id} at {base}{state}", nth + 1)?;
    }
    screen.write_all(skel_events::printable(&text).as_bytes())?;
    loop {
        write!(screen, "Number: ")?;
        screen.flush()?;
        let mut line = String::new();
        ensure!(
            keys.read_line(&mut line)? > 0,
            "you did not choose a model, so nothing was written"
        );
        match line.trim().parse::<usize>() {
            Ok(nth) if (1..=choices.len()).contains(&nth) => return Ok(choices.remove(nth - 1)),
            _ => writeln!(screen, "Type a number from 1 to {}.", choices.len())?,
        }
    }
}

fn port(base: &str) -> Option<u16> {
    url::Url::parse(base).ok()?.port()
}

/// The variable for the key of the server at `base`: Studio's own, or one that no other profile has.
pub fn variable(profile: &ProfileV2Name, base: &str) -> String {
    if port(base) == Some(STUDIO) {
        return config::STUDIO_TOKEN.to_string();
    }
    let name = profile.to_ascii_uppercase().replace('-', "_");
    format!("SKEL_{name}_KEY")
}

/// The profile, in the shape of `docs/skel/local.config.toml`.
fn profile_text(choice: &Choice, wire: Wire, env_key: Option<&str>) -> String {
    let text = |value: &str| TomlValue::String(value.to_string()).to_string();
    let window = match choice.model.context {
        Some(context) => format!(
            "# The context size that the server was started with.\nmodel_context_window = {context}\n"
        ),
        None => {
            "# Set this to the context size that the server was started with. Without it, a long\n\
                 # session can fail.\n\
                 # model_context_window = 32768\n"
                .to_string()
        }
    };
    let key = env_key.map(|key| {
        format!(
            "# The environment variable that holds the API key. Do not write the key itself here.\n\
             env_key = {}\n",
            text(key)
        )
    });
    let wire = match wire {
        Wire::Chat => "chat",
        _ => "responses",
    };
    format!(
        "# Written by skel init. With this profile, Skel sends your code only to the server below.\n\
         # Start the server yourself before you start Skel.\n\
         \n\
         # The ID that the server has for the model.\n\
         model = {model}\n\
         model_provider = \"local\"\n\
         {window}\
         # Commands can edit the project and temporary folders. Skel asks before one does more, such\n\
         # as use the network. With \"read-only\" they cannot edit anything unless you approve it.\n\
         sandbox_mode = \"workspace-write\"\n\
         approval_policy = \"on-request\"\n\
         check_for_update_on_startup = false\n\
         \n\
         [model_providers.local]\n\
         name = \"Local model\"\n\
         base_url = {base}\n\
         {key}\
         wire_api = \"{wire}\"\n",
        model = text(&choice.model.id),
        base = text(&choice.base),
        key = key.unwrap_or_default(),
    )
}

/// Writes the profile for its owner alone, and loads it as a session would. The one that was there
/// is kept, and comes back if the new one is refused. If its server is the person's `own`, it has to
/// be on this device or their network. Returns where the old one is now.
pub async fn write(
    home: &AbsolutePathBuf,
    profile: &ProfileV2Name,
    path: &Path,
    text: &str,
    own: bool,
) -> anyhow::Result<Option<PathBuf>> {
    let mut old = None;
    if path.exists() || path.is_symlink() {
        let kept = unused(path);
        std::fs::rename(path, &kept)
            .with_context(|| format!("could not rename {}", path.display()))?;
        old = Some(kept);
    }
    let written = match create(path, text) {
        Ok(()) => accepted(home, profile, own).await,
        Err(err) => Err(err).with_context(|| format!("could not write {}", path.display())),
    };
    let Err(err) = written else {
        return Ok(old);
    };
    let _ = std::fs::remove_file(path);
    if let Some(old) = old {
        std::fs::rename(&old, path).with_context(|| {
            format!(
                "could not rename {} back to {}",
                old.display(),
                path.display()
            )
        })?;
    }
    // A mistake can be in another file of the home, and be quoted.
    let why = Secrets::of(home).hide(&format!("{err:#}"));
    bail!("Skel cannot use the new profile, so nothing was written: {why}")
}

/// Where the profile at `path` can be kept: `NAME.config.toml.old`, or with a number after it once
/// that is there. An earlier one can be the person's own, which nothing else has.
fn unused(path: &Path) -> PathBuf {
    let named = |end: String| {
        let mut kept = path.as_os_str().to_owned();
        kept.push(end);
        PathBuf::from(kept)
    };
    let mut kept = named(".old".into());
    let mut nth = 2;
    while kept.exists() || kept.is_symlink() {
        kept = named(format!(".old{nth}"));
        nth += 1;
    }
    kept
}

fn create(path: &Path, text: &str) -> std::io::Result<()> {
    let mut own = std::fs::OpenOptions::new();
    own.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut own, 0o600);
    own.open(path)?.write_all(text.as_bytes())
}

async fn accepted(
    home: &AbsolutePathBuf,
    profile: &ProfileV2Name,
    own: bool,
) -> anyhow::Result<()> {
    let checked = config::check(home, profile).await?;
    ensure!(
        checked.self_hosted || !own,
        "its server is neither on this machine nor on your network"
    );
    Ok(())
}

/// What the person should know of the profile, besides that it is there.
fn notes(choice: &Choice, wire: Wire, env_key: Option<&str>, old: Option<&Path>) -> Vec<String> {
    let mut notes = vec![];
    if let Some(old) = old {
        notes.push(format!("The old profile is now {}.", old.display()));
    }
    let missing = match (choice.key, choice.model.loaded) {
        (true, _) => {
            "The server requires an API key, so Skel did not check the model or its context window."
        }
        (false, Some(false)) => "The model is not loaded, so its context window is not known yet.",
        (false, _) => "The server does not report the size of the context window.",
    };
    match choice.model.context {
        Some(context) => {
            notes.push(format!("The context window is {context} tokens."));
            notes.extend(config::small(context).map(|small| format!("Note: {small}.")));
        }
        None => notes.push(format!(
            "{missing} Set model_context_window in the profile. Otherwise Skel may assume a wrong \
             size, and a long session can fail."
        )),
    }
    match wire {
        Wire::Chat => notes.push(
            "This server has Chat Completions but not the Responses API, so the profile says \
             wire_api = \"chat\". Skel's support for Chat Completions is experimental. If a newer \
             version of the server has the Responses API, update it and write the profile again."
                .into(),
        ),
        Wire::Unknown => notes.push(
            "The server does not say whether it has the Responses API, which the profile uses. If \
             your first message fails with 404, it does not: change wire_api to \"chat\" in the \
             profile."
                .into(),
        ),
        Wire::Responses | Wire::Neither => {}
    }
    if let Some(key) = env_key {
        notes.push(format!(
            "Before you start Skel, put the server's API key into the variable {key}, in your \
             terminal or in .env in the Skel home. Do not write it into the profile."
        ));
    }
    notes
}

#[cfg(test)]
#[path = "init_tests.rs"]
mod tests;
