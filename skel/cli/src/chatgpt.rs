//! Sign in with ChatGPT for open-source clients. No Codex grants or API keys.
mod browser;
mod oauth;

use std::collections::BTreeMap;
use std::fs;
use std::io::IsTerminal;
use std::num::NonZeroU64;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use chrono::Utc;
use clap::Subcommand;
use codex_config::LoaderOverrides;
use codex_core_api::ConfigLoadOptions;
use codex_core_api::bootstrap_auth_config;
use codex_core_api::find_codex_home;
use codex_core_api::load_config_toml_with_layer_stack;
use codex_login::AuthCredentialsStoreMode;
use codex_protocol::config_types::ForcedLoginMethod;
use codex_protocol::config_types::ModelProviderAuthInfo;
use oauth::Api;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

const SIGN_IN: &str = "Sign in with skel --profile chatgpt login";
const ISSUER: &str = "https://auth.openai.com";
pub(super) const RESOURCE: &str = "https://api.openai.com/v1";
const DIRECT: &str = "chatgpt.tokens.use.direct";
const DYNAMIC: &str = "dynamic_agent_client";
/// How long a session token request waits for another Skel process that holds
/// the credential lock, for example one that is refreshing the same token.
const LOCK_WAIT: Duration = Duration::from_secs(40);
/// The session token command must finish within this time, which leaves room
/// for the lock wait plus a refresh (signing keys and token exchange).
const SESSION_TOKEN_TIMEOUT_MS: u64 = 90_000;
/// A running session asks for its token again after this long, so it picks up
/// a refreshed token well before the old one expires. Below the refresh floor.
const SESSION_TOKEN_RECHECK_MS: u64 = 5 * 60 * 1000;

#[derive(Subcommand)]
pub enum Command {
    /// Continue with ChatGPT in your system browser.
    Login {
        /// Use a saved label or register a new account under this label.
        #[arg(long, global = true)]
        account: Option<String>,
        /// Ask again for ChatGPT plan permission on a saved registration.
        #[arg(long)]
        consent: bool,
        #[command(subcommand)]
        action: Option<LoginAction>,
    },
    /// Revoke the selected ChatGPT session and remove its local tokens.
    Logout {
        #[arg(long)]
        account: Option<String>,
    },
    /// Print the access token for a running session, refreshing it when it is
    /// close to expiry. Run by the session itself, not by people.
    #[command(hide = true)]
    SessionToken {
        #[arg(long)]
        account: String,
    },
}

#[derive(Subcommand)]
pub enum LoginAction {
    /// Report saved account labels and local login status without network access.
    Status,
    /// Verify plan permission with the public model catalog. Sends no prompt.
    Verify,
}

// The old chatgpt-auth/auth.json belongs to a different OAuth client. Never
// deserialize, migrate, refresh or revoke it as an open-source registration.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registrations {
    ext_agent_host_id: String,
    active: Option<String>,
    accounts: BTreeMap<String, Account>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    client_id: String,
    // None only until this registration completes its first token exchange.
    subject: Option<String>,
    credentials: Option<Credentials>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    id_token: String,
    access_token: String,
    refresh_token: Option<String>,
    expires_at: i64,
    scopes: Vec<String>,
}

impl Credentials {
    fn direct(&self) -> bool {
        self.scopes.iter().any(|s| s == DIRECT)
    }
}

struct Store {
    _lock: fs::File,
    path: PathBuf,
    data: Registrations,
}

fn label_ok(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Store {
    /// Open the store, failing at once if another Skel process holds the lock.
    fn open(home: &Path) -> Result<Self> {
        Self::open_with(home, None)
    }

    /// Open the store, waiting up to `wait` for another Skel process to
    /// release the lock. Blocks the calling thread.
    fn open_waiting(home: &Path, wait: Duration) -> Result<Self> {
        Self::open_with(home, Some(wait))
    }

    fn open_with(home: &Path, wait: Option<Duration>) -> Result<Self> {
        let dir = home.join("chatgpt-auth");
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(error) = builder.create(&dir)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        let meta = dir.symlink_metadata()?;
        ensure!(meta.is_dir(), "Unsafe ChatGPT directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                meta.permissions().mode() & 0o077 == 0,
                "Make chatgpt-auth private (0700)"
            );
        }
        let path = dir.join("siwc.json");
        let lock_path = dir.join("siwc.lock");
        for file in [&lock_path, &path] {
            match file.symlink_metadata() {
                Ok(meta) => {
                    ensure!(meta.is_file(), "Unsafe ChatGPT credential path");
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        ensure!(meta.nlink() == 1, "Linked ChatGPT credential file");
                        ensure!(
                            meta.mode() & 0o077 == 0,
                            "Make ChatGPT credentials private (0600)"
                        );
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(lock_path)?;
        let deadline = wait.map(|wait| Instant::now() + wait);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock)
                    if deadline.is_some_and(|deadline| Instant::now() < deadline) =>
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => {
                    return Err(std::io::Error::from(error))
                        .context("Another Skel login operation is in progress");
                }
            }
        }
        let data: Registrations = if path.try_exists()? {
            serde_json::from_reader(fs::File::open(&path)?)
                .map_err(|_| anyhow::anyhow!("Invalid Skel ChatGPT registration file"))?
        } else {
            Registrations {
                ext_agent_host_id: Uuid::new_v4().urn().to_string(),
                active: None,
                accounts: BTreeMap::new(),
            }
        };
        let host = Uuid::parse_str(&data.ext_agent_host_id).ok();
        ensure!(
            host.is_some_and(
                |id| id.get_version_num() == 4 && id.urn().to_string() == data.ext_agent_host_id
            ) && data
                .active
                .as_ref()
                .is_none_or(|name| data.accounts.contains_key(name))
                && data.accounts.iter().all(|(name, a)| label_ok(name)
                    && browser::issued(&a.client_id)
                    && (a.credentials.is_none()
                        || a.subject.as_ref().is_some_and(|s| !s.is_empty()))),
            "Invalid ChatGPT registration"
        );
        Ok(Self {
            _lock: lock,
            path,
            data,
        })
    }

    fn save(&self) -> Result<()> {
        let mut tmp =
            tempfile::NamedTempFile::new_in(self.path.parent().context("Missing Skel home")?)?;
        serde_json::to_writer(&mut tmp, &self.data)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path)
            .context("Cannot save Skel ChatGPT credentials")?;
        Ok(())
    }

    fn register(&mut self, label: &str, client: &str) -> Result<()> {
        if let Some(existing) = self.data.accounts.get(label) {
            ensure!(existing.client_id == client, "ChatGPT registration changed");
            return Ok(());
        }
        ensure!(
            browser::issued(client) && !self.data.accounts.values().any(|a| a.client_id == client),
            "Missing or duplicate ChatGPT registration"
        );
        // Keep this ID if the one-time code expires. Only activate after ID validation.
        self.data.accounts.insert(
            label.to_owned(),
            Account {
                client_id: client.to_owned(),
                subject: None,
                credentials: None,
            },
        );
        self.save()
    }

    fn status(&self, label: &str) -> Result<()> {
        for name in self.data.accounts.keys() {
            let marker = if self.data.active.as_deref() == Some(name) {
                "*"
            } else {
                " "
            };
            eprintln!("{marker} {name}");
        }
        let creds = self
            .data
            .accounts
            .get(label)
            .and_then(|a| a.credentials.as_ref())
            .context(SIGN_IN)?;
        let expiry = if creds.expires_at <= Utc::now().timestamp() {
            "expired"
        } else {
            "unexpired"
        };
        let scope = if creds.direct() {
            "granted"
        } else {
            "disabled"
        };
        eprintln!(
            "Skel login {label}, access token {expiry}, ChatGPT plan permission {scope}. Billing unverified. Manage Skel at https://chatgpt.com/settings/usage"
        );
        Ok(())
    }
}

async fn api(home: &codex_core_api::AbsolutePathBuf) -> Result<Api> {
    let bootstrap = load_config_toml_with_layer_stack(
        home,
        None,
        vec![],
        ConfigLoadOptions {
            loader_overrides: LoaderOverrides {
                ignore_project_config: true,
                ..Default::default()
            },
            strict_config: true,
            ..Default::default()
        },
    )
    .await?;
    let config = bootstrap_auth_config(&home.join("chatgpt-auth"), &bootstrap)?;
    ensure!(
        config.is_login_method_allowed(ForcedLoginMethod::Chatgpt),
        "ChatGPT login is disabled by the current policy"
    );
    ensure!(
        config.auth_credentials_store_mode == AuthCredentialsStoreMode::File,
        "Skel ChatGPT requires file credential storage"
    );
    ensure!(
        config.chatgpt_base_url.is_none() && bootstrap.config_toml.openai_base_url.is_none(),
        "ChatGPT endpoint overrides are unsupported"
    );
    // The OSS registration binds a workspace but exposes no comparable workspace ID.
    ensure!(
        config.effective_chatgpt_workspaces().is_none(),
        "Cannot verify a required workspace ID with open-source sign-in"
    );
    let policy = super::config::network_policy(
        bootstrap
            .config_layer_stack
            .requirements_toml()
            .application
            .as_ref(),
    )?;
    Ok(Api::new(
        config
            .auth_route_config
            .http_client_factory()
            .clone()
            .with_network_policy(policy),
    ))
}

fn check_environment() -> Result<()> {
    for name in [
        codex_login::OPENAI_API_KEY_ENV_VAR,
        codex_login::CODEX_API_KEY_ENV_VAR,
        codex_login::CODEX_ACCESS_TOKEN_ENV_VAR,
        codex_login::CLIENT_ID_OVERRIDE_ENV_VAR,
        codex_login::REFRESH_TOKEN_URL_OVERRIDE_ENV_VAR,
        codex_login::REVOKE_TOKEN_URL_OVERRIDE_ENV_VAR,
        "OPENAI_BASE_URL",
        "OPENAI_API_BASE",
    ] {
        ensure!(
            std::env::var_os(name).is_none(),
            "Unset {name} for ChatGPT login"
        );
    }
    ensure!(
        !codex_login::is_workload_identity_selected(),
        "Remove workload identity settings for ChatGPT login"
    );
    Ok(())
}

/// How the login stands, by what is saved of it. Nothing is asked of a server, so one that was
/// revoked shows only when a session opens.
#[cfg(unix)]
pub fn standing(home: &Path) -> Result<skel_events::window::Standing> {
    use skel_events::window::Standing;

    let login = "skel --profile chatgpt login".to_string();
    // To open the store would make it.
    if !home.join("chatgpt-auth/siwc.json").try_exists()? {
        return Ok(Standing::SignedOut { login });
    }
    check_environment()?;
    let store = Store::open_waiting(home, Duration::from_secs(5))?;
    let Some(label) = store.data.active.clone() else {
        return Ok(Standing::SignedOut { login });
    };
    let account = store.data.accounts.get(&label);
    let soon = Utc::now().timestamp() + oauth::REFRESH_FLOOR;
    Ok(match account.and_then(|own| own.credentials.as_ref()) {
        None => Standing::SignedOut { login },
        Some(own) if !own.direct() => Standing::WrongAccount {
            why: "This login may not use the ChatGPT plan".into(),
            login: format!("{login} --account {} --consent", skel_tui::quoted(&label)),
        },
        Some(own) if own.expires_at <= soon && own.refresh_token.is_none() => {
            Standing::SignedOut { login }
        }
        Some(_) => Standing::Ready {
            labels: vec![label],
        },
    })
}

/// Signs in from the desktop window, in the person's browser, until `stop`. The login goes where
/// `skel --profile chatgpt login` puts it, and the window hears nothing of it.
#[cfg(unix)]
pub async fn sign_in(
    home: &codex_core_api::AbsolutePathBuf,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<()> {
    check_environment()?;
    let api = api(home).await?;
    let mut store = Store::open(home)?;
    let label = store.data.active.clone();
    let label = label.unwrap_or_else(|| "default".into());
    let account = store.data.accounts.get(&label);
    // Someone who did not allow the plan's use is asked for that again.
    let saved = account.and_then(|own| own.credentials.as_ref());
    let consent = saved.is_some_and(|own| !own.direct());
    store.save()?;
    let attempt = browser::Attempt::new(&store.data.ext_agent_host_id, account, consent)?;
    let grant = tokio::task::spawn_blocking(move || attempt.wait_until(&stop))
        .await
        .map_err(|_| anyhow::anyhow!("Browser sign-in interrupted"))??;
    api.exchange(&mut store, &label, grant).await
}

/// A per-launch attestation is scoped to one selected registration. The model
/// catalog checks plan permission only. It cannot establish spending controls.
pub async fn authorize(config: &mut codex_core_api::Config, label: &str) -> Result<String> {
    use sha2::Digest;
    use sha2::Sha256;

    check_environment()?;
    ensure!(
        config.forced_login_method != Some(ForcedLoginMethod::Api)
            && config.forced_chatgpt_workspace_id.is_none(),
        "ChatGPT cannot satisfy the selected login or workspace restriction"
    );
    let home = &config.codex_home;
    let mut store = Store::open(home)?;
    ensure!(
        label_ok(label) && store.data.active.as_deref() == Some(label),
        "ChatGPT verified account must match the active sign-in. {SIGN_IN}"
    );
    let models = api(home).await?.visible_models(&mut store, label).await?;
    ensure!(
        config
            .model
            .as_ref()
            .is_some_and(|model| models.contains(model)),
        "Selected model is unavailable for this ChatGPT account. Check login verify"
    );
    let account = &store.data.accounts[label];
    ensure!(account.credentials.is_some(), "{SIGN_IN}");
    let digest = Sha256::digest(serde_json::to_vec(&(
        &account.client_id,
        account.subject.as_deref().context(SIGN_IN)?,
        label,
    ))?);
    let provider = &mut config.model_provider;
    ensure!(
        config.model_provider_id == crate::config::CHATGPT
            && provider.is_stateless()
            && provider.base_url.as_deref() == Some(RESOURCE)
            && provider.env_key.is_none(),
        "Unexpected ChatGPT route"
    );
    ensure!(
        provider.experimental_bearer_token.is_none() && provider.auth.is_none(),
        "Unexpected ChatGPT route"
    );
    // The session gets its bearer from this executable rather than a fixed
    // token, so it can refresh it mid-session: before expiry on recheck, and
    // once after a 401. No key environment or stock AuthManager, and the
    // config file and transcript stay token-free.
    //
    // This runs with the person's rights and outside any sandbox, so it is the file that runs, not its
    // path: `config::itself` gives `/proc/self/exe`, which re-runs this very Skel. A command that could
    // write the folder of `skel` cannot make a refresh start another program at the path, and a refresh
    // still works after a normal update of Skel, when the old file at the path is gone.
    let exe = config
        .codex_self_exe
        .as_deref()
        .context("Cannot locate the Skel executable for ChatGPT token refresh")?;
    provider.auth = Some(session_auth(exe, home, label)?);
    provider
        .validate()
        .map_err(|error| anyhow::anyhow!("Unexpected ChatGPT route: {error}"))?;
    config
        .model_providers
        .insert(config.model_provider_id.clone(), provider.clone());
    Ok(format!("chatgpt:siwc:included:{digest:x}"))
}

/// Provider auth that runs `skel --profile chatgpt session-token` for the
/// selected account. Core caches its output, reruns it after the recheck
/// interval, and reruns it once to retry a request that got a 401.
fn session_auth(
    exe: &Path,
    home: &codex_core_api::AbsolutePathBuf,
    label: &str,
) -> Result<ModelProviderAuthInfo> {
    ensure!(
        exe.is_absolute(),
        "Cannot locate the Skel executable for ChatGPT token refresh"
    );
    let command = exe
        .to_str()
        .context("The Skel executable path must be UTF-8")?
        .to_owned();
    Ok(ModelProviderAuthInfo {
        command,
        args: ["--profile", "chatgpt", "session-token", "--account", label]
            .map(|arg| arg.to_owned().into())
            .into(),
        timeout_ms: NonZeroU64::new(SESSION_TOKEN_TIMEOUT_MS).context("token timeout")?,
        refresh_interval_ms: SESSION_TOKEN_RECHECK_MS,
        cwd: home.clone(),
    })
}

/// Print the selected account's access token to stdout, refreshing it under
/// the credential lock when it is close to expiry. Concurrent callers, in this
/// or another Skel process, wait for the lock and reuse a completed refresh,
/// so a single-use refresh token is spent once.
async fn session_token(home: &codex_core_api::AbsolutePathBuf, label: &str) -> Result<()> {
    use std::io::Write;

    check_environment()?;
    let path = home.to_path_buf();
    let mut store = tokio::task::spawn_blocking(move || Store::open_waiting(&path, LOCK_WAIT))
        .await
        .map_err(|_| anyhow::anyhow!("ChatGPT credential lock interrupted"))??;
    ensure!(
        label_ok(label) && store.data.active.as_deref() == Some(label),
        "ChatGPT session account is no longer the active sign-in. {SIGN_IN}"
    );
    let token = api(home).await?.session_token(&mut store, label).await?;
    drop(store);
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(token.as_bytes())?;
    stdout.flush()?;
    Ok(())
}

/// What a sign-out has to say of ChatGPT's side. `revoked` is whether ChatGPT confirmed it, or
/// `None` when there was no refresh token to revoke.
fn left_at_chatgpt(revoked: Option<bool>) -> Option<&'static str> {
    match revoked {
        Some(true) => None,
        Some(false) => Some("Remote revocation unconfirmed. Disconnect Skel in ChatGPT Settings."),
        None => Some(
            "Nothing was revoked at ChatGPT: the saved login has no refresh token. Disconnect Skel in ChatGPT Settings.",
        ),
    }
}

pub async fn run(command: Command) -> Result<()> {
    let home = find_codex_home()?;
    let selected = match &command {
        Command::Login { account, .. } | Command::Logout { account } => account.clone(),
        Command::SessionToken { account } => return session_token(&home, account).await,
    };
    let mut store = Store::open(&home)?;
    let label = selected
        .or_else(|| store.data.active.clone())
        .unwrap_or_else(|| "default".into());
    ensure!(
        label_ok(&label),
        "Use a short account label with letters, digits, - or _"
    );
    let Command::Login {
        action, consent, ..
    } = command
    else {
        let Some(creds) = store
            .data
            .accounts
            .get_mut(&label)
            .and_then(|a| a.credentials.take())
        else {
            eprintln!("No Skel open-source login for {label}");
            return Ok(());
        };
        let revoked = match creds.refresh_token {
            Some(refresh) => Some(match api(&home).await {
                Ok(api) => {
                    let client = &store.data.accounts[&label].client_id;
                    api.revoke(client, &refresh).await
                }
                Err(_) => false,
            }),
            None => None,
        };
        store.save()?;
        eprintln!("Signed out of Skel locally for {label}");
        if let Some(left) = left_at_chatgpt(revoked) {
            eprintln!("{left}");
        }
        return Ok(());
    };
    check_environment()?;
    ensure!(
        !consent || action.is_none(),
        "Use --consent only for interactive login"
    );
    let api = api(&home).await?;
    match action {
        Some(LoginAction::Status) => store.status(&label),
        Some(LoginAction::Verify) => api.verify(&mut store, &label).await,
        None => {
            ensure!(
                std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
                "Run skel --profile chatgpt login in a terminal"
            );
            let account = store.data.accounts.get(&label);
            ensure!(
                !consent || account.is_some(),
                "Use --consent on a saved registration"
            );
            store.save()?;
            let attempt = browser::Attempt::new(&store.data.ext_agent_host_id, account, consent)?;
            let grant = tokio::task::spawn_blocking(move || attempt.wait())
                .await
                .map_err(|_| anyhow::anyhow!("Browser sign-in interrupted"))??;
            api.exchange(&mut store, &label, grant).await?;
            eprintln!("Signed in with ChatGPT as Skel account {label}.");
            store.status(&label)
        }
    }
}

#[cfg(test)]
#[path = "chatgpt_tests.rs"]
mod tests;
