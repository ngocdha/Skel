//! Sign in with ChatGPT for open-source clients. No Codex grants or API keys.
mod browser;
mod oauth;

use std::collections::BTreeMap;
use std::fs;
use std::io::IsTerminal;
use std::path::Path;
use std::path::PathBuf;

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
use oauth::Api;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

const SIGN_IN: &str = "Sign in with skel --profile chatgpt login";
const ISSUER: &str = "https://auth.openai.com";
pub(super) const RESOURCE: &str = "https://api.openai.com/v1";
const DIRECT: &str = "chatgpt.tokens.use.direct";
const DYNAMIC: &str = "dynamic_agent_client";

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
    fn open(home: &Path) -> Result<Self> {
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
        lock.try_lock()
            .context("Another Skel login operation is in progress")?;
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
    let creds = account.credentials.as_ref().context(SIGN_IN)?;
    let digest = Sha256::digest(serde_json::to_vec(&(
        &account.client_id,
        account.subject.as_deref().context(SIGN_IN)?,
        label,
    ))?);
    let provider = &mut config.model_provider;
    ensure!(
        config.model_provider_id == "chatgpt"
            && provider.is_stateless()
            && provider.base_url.as_deref() == Some(RESOURCE)
            && provider.env_key.is_none(),
        "Unexpected ChatGPT route"
    );
    // Runtime-only bearer on the single validated provider. No key environment
    // or stock AuthManager. Keep the config file and transcript token-free.
    provider.experimental_bearer_token = Some(creds.access_token.clone().into());
    config
        .model_providers
        .insert(config.model_provider_id.clone(), provider.clone());
    Ok(format!("chatgpt:siwc:included:{digest:x}"))
}

pub async fn run(command: Command) -> Result<()> {
    let home = find_codex_home()?;
    let mut store = Store::open(&home)?;
    let selected = match &command {
        Command::Login { account, .. } | Command::Logout { account } => account.clone(),
    };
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
        let revoked = match (creds.refresh_token, api(&home).await) {
            (Some(refresh), Ok(api)) => {
                api.revoke(&store.data.accounts[&label].client_id, &refresh)
                    .await
            }
            (None, _) => true,
            _ => false,
        };
        store.save()?;
        eprintln!("Signed out of Skel locally for {label}");
        if !revoked {
            eprintln!("Remote revocation unconfirmed. Disconnect Skel in ChatGPT Settings.");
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
