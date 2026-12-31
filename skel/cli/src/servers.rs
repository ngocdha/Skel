//! What a model server on this device or the person's own network says of itself: whether it answers,
//! which models it has, which of them is loaded and with how large a context. `skel init` writes a
//! profile from this and `skel doctor` compares one with it.
//!
//! Nothing here can make a model work or cost a token. No key is sent, no proxy is used and no
//! redirect is followed, as on the route of a session to such a server. Whoever calls this has
//! checked with [`crate::config::self_hosted`] that the address is no public one.

use std::time::Duration;

use anyhow::Context;
use codex_http_client::HttpClient;
use codex_http_client::HttpClientBuilder;
use codex_http_client::HttpError;
use codex_http_client::HttpResponse;
use codex_http_client::bounded_response_bytes;
use serde_json::Value;

/// A server on this device or nearby answers these at once, also while its model works.
const CONNECT: Duration = Duration::from_secs(1);
const ANSWER: Duration = Duration::from_secs(3);
/// A list of every model there is stays far below this.
const MOST: usize = 4 * 1024 * 1024;

/// A model that a server has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    /// Other names the server knows it by.
    pub aliases: Vec<String>,
    /// Whether it is in memory. Not every server says.
    pub loaded: Option<bool>,
    /// The context that one request can have, as the server was started. Not what the model was
    /// trained for, which servers also tell.
    pub context: Option<i64>,
}

impl Model {
    /// Whether a profile that asks for `name` gets this one. Ollama leaves `:latest` out.
    pub fn is(&self, name: &str) -> bool {
        let same = |own: &str| own == name || own.strip_suffix(":latest") == Some(name);
        same(&self.id) || self.aliases.iter().any(|own| same(own))
    }
}

/// How a server answered when it was asked for its models.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Models(Vec<Model>),
    /// It answers only to a key, which it was not sent.
    WantsKey,
    /// Something answers that has no list of models there.
    Strange(String),
    /// Nothing answers, and why.
    Silent(String),
}

/// The API that a server has for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wire {
    Responses,
    /// Only Chat Completions.
    Chat,
    Neither,
    /// It does not say, for example because it wants a key first.
    Unknown,
}

/// The client for every request here. Making it reads the system's certificates, so one is enough.
pub fn client() -> anyhow::Result<HttpClient> {
    HttpClientBuilder::new()
        .without_redirects()
        .without_request_logging()
        .connect_timeout(CONNECT)
        .build_direct()
        .context("could not prepare a connection to the model servers")
}

/// Asks the server at `base`, which is the `base_url` of a profile, what it has.
pub async fn ask(client: &HttpClient, base: &str) -> Said {
    let base = base.trim_end_matches('/');
    let response = match client
        .get(format!("{base}/models"))
        .timeout(ANSWER)
        .send()
        .await
    {
        Ok(response) => response,
        Err(err) => return Said::Silent(why(&err)),
    };
    let status = response.status();
    if matches!(status.as_u16(), 401 | 403) {
        return Said::WantsKey;
    }
    if status.is_redirection() {
        return Said::Strange("it redirects, and Skel does not follow redirects".into());
    }
    if !status.is_success() {
        return Said::Strange(format!("HTTP {}", status.as_u16()));
    }
    let list = body(response).await;
    let Some(mut models) = list.as_ref().and_then(listed) else {
        return Said::Strange("it returned something else".into());
    };
    // Each of these is one kind of server's own. The others answer that there is no such thing.
    let root = base.strip_suffix("/v1").unwrap_or(base);
    let (llama, ollama, studio) = tokio::join!(
        get(client, format!("{root}/props")),
        get(client, format!("{root}/api/ps")),
        get(client, format!("{root}/api/v0/models")),
    );
    if let Some(running) = ollama {
        add_ollama(&mut models, &running);
    }
    if let Some(all) = studio {
        add_lm_studio(&mut models, &all);
    }
    if let Some(props) = llama {
        add_llama(&mut models, &props);
    }
    Said::Models(models)
}

/// Which API the server at `base` has, by requests that no server can answer with a model's words.
pub async fn wire(client: &HttpClient, base: &str) -> Wire {
    let base = base.trim_end_matches('/');
    match has(client, &format!("{base}/responses")).await {
        Some(true) => Wire::Responses,
        None => Wire::Unknown,
        Some(false) => match has(client, &format!("{base}/chat/completions")).await {
            Some(true) => Wire::Chat,
            Some(false) => Wire::Neither,
            None => Wire::Unknown,
        },
    }
}

/// Whether the server takes a POST at `url`. Most say so when they get a GET there: 405, not 404.
/// llama.cpp says 404 to that for every address, so it is then sent a POST with no body at all,
/// which names no model and holds no prompt. It refuses that with 400 where it has the address.
async fn has(client: &HttpClient, url: &str) -> Option<bool> {
    let asked = client.get(url).timeout(ANSWER).send().await.ok()?;
    match asked.status().as_u16() {
        405 => return Some(true),
        401 | 403 => return None,
        _ => {}
    }
    let asked = client.post(url).timeout(ANSWER).send().await.ok()?;
    match asked.status().as_u16() {
        404 | 405 => Some(false),
        400 | 411 | 415 | 422 | 500 => Some(true),
        _ => None,
    }
}

/// The JSON at `url`, if there is any.
async fn get(client: &HttpClient, url: String) -> Option<Value> {
    let response = client.get(url).timeout(ANSWER).send().await.ok()?;
    match response.status().is_success() {
        true => body(response).await,
        false => None,
    }
}

async fn body(response: HttpResponse) -> Option<Value> {
    let bytes = bounded_response_bytes(response, MOST).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The innermost reason, without the address, which whoever says this names itself.
fn why(err: &HttpError) -> String {
    let mut inner: &dyn std::error::Error = err;
    while let Some(source) = inner.source() {
        inner = source;
    }
    inner.to_string()
}

/// The models of `GET /models`, which every server has in the shape OpenAI gave it.
fn listed(list: &Value) -> Option<Vec<Model>> {
    let all = list.get("data")?.as_array()?;
    let models = all.iter().filter_map(|own| {
        // llama.cpp, when it loads models itself.
        let status = own.pointer("/status/value").and_then(Value::as_str);
        if status == Some("incomplete") {
            return None;
        }
        // Unsloth Studio says it in a word of its own.
        let loaded = own.get("loaded").and_then(Value::as_bool);
        let loaded = loaded.or(status.map(|status| matches!(status, "loaded" | "sleeping")));
        // llama.cpp, then vLLM. `context_length` is what others call the model's own limit, so it
        // counts only from the two that say what is loaded.
        let context = size(own.pointer("/meta/n_ctx"))
            .or_else(|| size(own.get("max_model_len")))
            .or_else(|| size(own.get("context_length")).filter(|_| loaded.is_some()));
        let aliases = own.get("aliases").and_then(Value::as_array);
        let aliases = aliases.into_iter().flatten().filter_map(Value::as_str);
        Some(Model {
            id: own.get("id")?.as_str()?.to_string(),
            aliases: aliases.map(str::to_string).collect(),
            loaded,
            context,
        })
    });
    Some(models.collect())
}

/// `GET /props` of llama.cpp: the context of one slot, whatever the model is called.
fn add_llama(models: &mut [Model], props: &Value) {
    let context = size(props.pointer("/default_generation_settings/n_ctx"));
    let mut running = models.iter_mut().filter(|own| own.loaded != Some(false));
    if let (Some(only), None) = (running.next(), running.next()) {
        only.context = only.context.or(context);
    }
}

/// `GET /api/ps` of Ollama: the models in memory. The list has every model that is installed.
fn add_ollama(models: &mut [Model], running: &Value) {
    let Some(running) = running.get("models").and_then(Value::as_array) else {
        return;
    };
    for model in models {
        let named = |own: &&Value| {
            ["name", "model"]
                .iter()
                .any(|name| own.get(*name).and_then(Value::as_str) == Some(&model.id))
        };
        let own = running.iter().find(named);
        model.loaded = Some(own.is_some());
        model.context = own.and_then(|own| size(own.get("context_length")));
    }
}

/// `GET /api/v0/models` of LM Studio, which also has models that write no text.
fn add_lm_studio(models: &mut Vec<Model>, all: &Value) {
    let Some(all) = all.get("data").and_then(Value::as_array) else {
        return;
    };
    let find = |id: &str| {
        let mut all = all.iter();
        all.find(|own| own.get("id").and_then(Value::as_str) == Some(id))
    };
    let text = |own: &Value, name: &str| own.get(name).and_then(Value::as_str).map(str::to_string);
    models.retain(|model| {
        find(&model.id).and_then(|own| text(own, "type")).as_deref() != Some("embeddings")
    });
    for model in models {
        let Some(own) = find(&model.id) else {
            continue;
        };
        if let Some(state) = text(own, "state") {
            model.loaded = Some(state == "loaded");
        }
        model.context = model
            .context
            .or_else(|| size(own.get("loaded_context_length")));
    }
}

/// A size that says something: a server without a model says 0.
fn size(value: Option<&Value>) -> Option<i64> {
    value?.as_i64().filter(|size| *size > 0)
}

#[cfg(test)]
#[path = "servers_tests.rs"]
mod tests;
