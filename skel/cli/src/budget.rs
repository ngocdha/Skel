//! Ceilings on what a session may use: `--max-requests`, `--max-tokens` and `--max-spend`, or the
//! same under `[skel]` in the profile.
//!
//! A session that nobody watches can send requests for as long as its server takes them. Core
//! asks here before each one, and a session at a ceiling sends no more: the turn ends, and an
//! unattended run exits with a status of its own. The request that crosses a ceiling still
//! completes, since what it costs is known only once it has.
//!
//! Tokens and money count for the whole session, what earlier runs of it used included. Requests
//! count for this run, as the record does not hold them. Skel knows no prices: money is counted
//! with the profile's `[skel.price]`, and a ceiling on it is refused without one.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use anyhow::Context;
use anyhow::ensure;
use codex_config::config_toml::SkelPrice;
use codex_extension_api::ExtensionFuture;
use codex_extension_api::ModelRequestContributor;
use codex_extension_api::ModelRequestInput;
use codex_extension_api::ModelRequestKind;
use codex_extension_api::ModelResponseError;
use codex_extension_api::ModelResponseInterceptor;
use codex_extension_api::ModelResponseStream;
use codex_extension_api::ResponseEvent;
use codex_protocol::protocol::TokenUsage;
use futures::StreamExt;
use serde_json::Value;
use serde_json::json;

/// A millionth of a US dollar, so that money is counted in whole numbers.
type Micros = u64;

const MILLION: u128 = 1_000_000;

/// What the person asked for, as the command line or the profile says it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Asked {
    pub(crate) requests: Option<u64>,
    pub(crate) tokens: Option<u64>,
    /// In US dollars.
    pub(crate) spend: Option<f64>,
}

impl Asked {
    /// The options that say the same on a command line.
    pub(crate) fn options(self) -> Vec<String> {
        let requests = self.requests.map(|most| format!("--max-requests={most}"));
        let tokens = self.tokens.map(|most| format!("--max-tokens={most}"));
        let spend = self.spend.map(|most| format!("--max-spend={most}"));
        [requests, tokens, spend].into_iter().flatten().collect()
    }

    /// Each of `self` that is set, else that of `other`.
    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            requests: self.requests.or(other.requests),
            tokens: self.tokens.or(other.tokens),
            spend: self.spend.or(other.spend),
        }
    }
}

/// A price in millionths of a dollar for a million tokens, which is dollars for a token times
/// 10^12.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Price {
    input: u64,
    cached: u64,
    /// For input that the server also writes to its cache.
    written: u64,
    output: u64,
}

impl Price {
    pub(crate) fn of(own: SkelPrice) -> anyhow::Result<Self> {
        let cached = own.cached_input.unwrap_or(own.input);
        let input = micros(own.input).context("[skel.price] input")?;
        Ok(Self {
            input,
            cached: micros(cached).context("[skel.price] cached_input")?,
            // Claude and OpenAI's newer models ask a quarter more for it, and they report it.
            written: input.saturating_add(input.div_ceil(4)),
            output: micros(own.output).context("[skel.price] output")?,
        })
    }

    /// What so many tokens cost, in dollars, to be shown and not to be counted on with.
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn dollars(&self, input: u64, cached: u64, written: u64, output: u64) -> f64 {
        let used = Used {
            input,
            cached,
            written,
            output,
            ..Used::default()
        };
        self.cost(&used) as f64 / 1e6
    }

    /// What `used` costs. A server that reports more cached input than input is not believed.
    fn cost(&self, used: &Used) -> Micros {
        let cached = used.cached.min(used.input);
        let written = used.written.min(used.input - cached);
        let fresh = used.input - cached - written;
        let cost = u128::from(fresh) * u128::from(self.input)
            + u128::from(cached) * u128::from(self.cached)
            + u128::from(written) * u128::from(self.written)
            + u128::from(used.output) * u128::from(self.output);
        // Rounded up: a ceiling is no place to lose a part of a cent.
        Micros::try_from(cost.div_ceil(MILLION)).unwrap_or(Micros::MAX)
    }
}

/// `dollars` in millionths, if it is an amount of money.
fn micros(dollars: f64) -> anyhow::Result<Micros> {
    ensure!(
        dollars.is_finite() && (0.0..=1e9).contains(&dollars),
        "{dollars} is not an amount in US dollars"
    );
    // The check above keeps it in range.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok((dollars * 1e6).round() as Micros)
}

/// Millionths of a dollar as people write them: `$0.42`, and `$0.0031` for less than a cent.
fn dollars(micros: Micros) -> String {
    let (whole, part) = (micros / 1_000_000, micros % 1_000_000);
    match micros {
        0..10_000 if micros > 0 => format!("${whole}.{:04}", part.div_ceil(100)),
        _ => format!("${whole}.{:02}", part / 10_000),
    }
}

/// What the session used so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Used {
    requests: u64,
    input: u64,
    cached: u64,
    written: u64,
    output: u64,
}

impl Used {
    fn tokens(&self) -> u64 {
        self.input.saturating_add(self.output)
    }

    fn add(&mut self, usage: &TokenUsage) {
        let count = |tokens: i64| u64::try_from(tokens).unwrap_or(0);
        let input = count(usage.input_tokens);
        // No more than this request had, or the rest would make the next one cheaper.
        let cached = count(usage.cached_input_tokens).min(input);
        let written = count(usage.cache_write_input_tokens).min(input - cached);
        self.input = self.input.saturating_add(input);
        self.cached = self.cached.saturating_add(cached);
        self.written = self.written.saturating_add(written);
        self.output = self.output.saturating_add(count(usage.output_tokens));
    }
}

/// The ceiling that stopped a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ceiling {
    Requests,
    Tokens,
    Spend,
}

impl Ceiling {
    /// Its name in the JSON records.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::Tokens => "tokens",
            Self::Spend => "spend",
        }
    }
}

#[derive(Debug, Default)]
struct State {
    used: Used,
    hit: Option<Ceiling>,
}

/// The ceilings of one session and what it used against them.
#[derive(Debug)]
pub(crate) struct Budget {
    requests: Option<u64>,
    tokens: Option<u64>,
    spend: Option<Micros>,
    price: Option<Price>,
    state: Arc<Mutex<State>>,
}

impl Budget {
    /// The budget for what was `asked`, with the profile's `price`. `None` where nothing is to be
    /// counted: no ceiling and no price.
    pub(crate) fn new(asked: Asked, price: Option<SkelPrice>) -> anyhow::Result<Option<Arc<Self>>> {
        let price = price.map(Price::of).transpose()?;
        let spend = asked
            .spend
            .map(|spend| micros(spend).context("the spending limit"))
            .transpose()?;
        ensure!(
            asked.requests != Some(0) && asked.tokens != Some(0) && spend != Some(0),
            "a limit of 0 allows no requests: raise it or leave the option out"
        );
        ensure!(
            spend.is_none() || price.is_some(),
            "a spending limit needs the model's price, which Skel does not know. Add it to the \
             profile, in US dollars per million tokens, from your provider's price list:\n\
             [skel.price]\ninput = 0.00\ncached_input = 0.00\noutput = 0.00\n\
             Or use --max-tokens, which needs no price"
        );
        if asked == Asked::default() && price.is_none() {
            return Ok(None);
        }
        Ok(Some(Arc::new(Self {
            requests: asked.requests,
            tokens: asked.tokens,
            spend,
            price,
            state: Arc::default(),
        })))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts what a resumed session used in its earlier runs.
    pub(crate) fn began_with(&self, usage: &TokenUsage) {
        self.state().used.add(usage);
    }

    /// The ceiling that is reached, if one is. Asked before each request.
    fn reached(&self) -> Option<Ceiling> {
        let mut state = self.state();
        let used = state.used;
        let over = |most: Option<u64>, used: u64| most.is_some_and(|most| used >= most);
        let cost = self.price.map(|price| price.cost(&used));
        let hit = if over(self.requests, used.requests) {
            Some(Ceiling::Requests)
        } else if over(self.tokens, used.tokens()) {
            Some(Ceiling::Tokens)
        } else if over(self.spend, cost.unwrap_or(0)) {
            Some(Ceiling::Spend)
        } else {
            None
        };
        // The first one stays the reason: later requests are refused for it too.
        state.hit = state.hit.or(hit);
        hit
    }

    /// The ceiling that stopped the session, once one has.
    pub(crate) fn hit(&self) -> Option<Ceiling> {
        self.state().hit
    }

    /// Why the session stopped and how to go on, for the person.
    pub(crate) fn stopped(&self) -> Option<String> {
        let (reached, option) = self.at()?;
        let next = match self.hit()? {
            // Each run counts its own.
            Ceiling::Requests => format!("resume it: {option} counts from 0 in each run"),
            Ceiling::Tokens | Ceiling::Spend => format!("resume it with a higher {option}"),
        };
        Some(format!(
            "the session reached its limit: {reached}. Skel sent nothing more. To continue, {next}"
        ))
    }

    /// What was used of how much, once a ceiling stopped the session, and the option that sets it.
    pub(crate) fn at(&self) -> Option<(String, &'static str)> {
        let ceiling = self.hit()?;
        let used = self.state().used;
        Some(match ceiling {
            Ceiling::Requests => (
                format!(
                    "{} of {} requests",
                    used.requests,
                    self.requests.unwrap_or_default()
                ),
                "--max-requests",
            ),
            Ceiling::Tokens => (
                format!(
                    "{} of {} tokens",
                    used.tokens(),
                    self.tokens.unwrap_or_default()
                ),
                "--max-tokens",
            ),
            Ceiling::Spend => (
                format!(
                    "{} of {}",
                    dollars(self.price.map_or(0, |price| price.cost(&used))),
                    dollars(self.spend.unwrap_or_default())
                ),
                "--max-spend",
            ),
        })
    }

    /// The ceilings as `thread.started` names them. `None` where there is none.
    pub(crate) fn limits(&self) -> Option<Value> {
        let mut limits = serde_json::Map::new();
        if let Some(requests) = self.requests {
            limits.insert("requests".into(), json!(requests));
        }
        if let Some(tokens) = self.tokens {
            limits.insert("tokens".into(), json!(tokens));
        }
        if let Some(spend) = self.spend {
            limits.insert("spend_usd".into(), usd(spend));
        }
        (!limits.is_empty()).then_some(Value::Object(limits))
    }

    /// What the session used so far, for the last record of a turn.
    pub(crate) fn used(&self) -> Value {
        let used = self.state().used;
        let mut said = json!({"requests": used.requests, "tokens": used.tokens()});
        if let Some(price) = self.price {
            said["spend_usd"] = usd(price.cost(&used));
        }
        said
    }

    /// One line for someone at a terminal, as the session starts.
    pub(crate) fn told(&self) -> Option<String> {
        let mut most = vec![];
        if let Some(requests) = self.requests {
            most.push(format!("{requests} requests"));
        }
        if let Some(tokens) = self.tokens {
            most.push(format!("{tokens} tokens"));
        }
        if let Some(spend) = self.spend {
            most.push(dollars(spend));
        }
        (!most.is_empty()).then(|| format!("stops at {}", most.join(", ")))
    }
}

/// Millionths of a dollar as a JSON number of dollars.
fn usd(micros: Micros) -> Value {
    // Money in a record is for reading, and a session spends far less than loses a digit here.
    #[allow(clippy::cast_precision_loss)]
    let dollars = micros as f64 / 1e6;
    json!(dollars)
}

impl ModelRequestContributor for Budget {
    fn budget_exhausted<'a>(&'a self, _thread_id: &'a str) -> ExtensionFuture<'a, bool> {
        Box::pin(async move { self.reached().is_some() })
    }

    fn request(&self, input: ModelRequestInput<'_>) -> Option<Box<dyn ModelResponseInterceptor>> {
        if input.kind != ModelRequestKind::Generation {
            return None;
        }
        // Each one that is sent counts, one that then fails too: that is what a loop is made of.
        let mut state = self.state();
        state.used.requests = state.used.requests.saturating_add(1);
        drop(state);
        Some(Box::new(Response(Arc::clone(&self.state))))
    }
}

/// One response on its way to Core: what it says it used is counted before the next request.
struct Response(Arc<Mutex<State>>);

impl ModelResponseInterceptor for Response {
    fn intercept(self: Box<Self>, stream: ModelResponseStream) -> ModelResponseStream {
        let looked = stream.inspect(move |event| {
            let usage = match event {
                Ok(ResponseEvent::Completed { token_usage, .. }) => token_usage.as_ref(),
                // An answer that was cut off is paid for too, and Core records it.
                Err(ModelResponseError::ResponseIncomplete(cut)) => cut.token_usage.as_ref(),
                Ok(_) | Err(_) => None,
            };
            if let Some(usage) = usage {
                let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
                state.used.add(usage);
            }
        });
        looked.boxed()
    }
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
