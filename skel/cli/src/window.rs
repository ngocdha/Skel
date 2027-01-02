//! `skel --window`: the engine of a desktop window, which starts it and speaks with it over its
//! stdin and stdout, by the protocol in [`skel_events::window`].
//!
//! It answers questions until the window opens a session, and is that session's own process from
//! then on. When the window goes away, however it does, the session ends as when a terminal is
//! closed.

mod past;
mod tidy;
mod work;

use std::collections::HashSet;
use std::collections::VecDeque;
use std::fs::File;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Context;
use anyhow::ensure;
use codex_config::ProfileV2Name;
use codex_config::config_toml::ConfigToml;
use codex_core::config::edit::ConfigEdit;
use codex_core::config::edit::ConfigEditsBuilder;
use codex_core::config::resolve_profile_v2_config_path;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::Arg0DispatchPaths;
use codex_core_api::ThreadId;
use codex_core_api::find_codex_home;
use skel_events::Event;
use skel_events::Request;
use skel_events::Session;
use skel_events::window;
use skel_events::window::Confirms;
use skel_events::window::Down;
use skel_events::window::Hello;
use skel_events::window::Home;
use skel_events::window::Open;
use skel_events::window::Profile;
use skel_events::window::Run;
use skel_events::window::Standing;
use skel_events::window::Tree;
use skel_events::window::Trees;
use skel_events::window::Up;
use tokio::sync::mpsc;

use crate::Args;
use crate::Command;
use crate::Exit;
use crate::budget::Budget;
use crate::chatgpt;
use crate::claude;
use crate::config;
use crate::export;
use crate::init;
use crate::key_file;
use crate::models;
use crate::panels;
use crate::panels::Panels;
use crate::prune;
use crate::services;
use crate::sessions;
use crate::sessions::listed_as;
use crate::spending;
use crate::terminal::complain;
use crate::worktree;
use work::Job;

/// The hidden first argument of an engine.
const WINDOW: &str = "--window";
/// The most sessions that one look returns.
const MOST: usize = 500;
/// How long the window may take to read the last words. A session is saved by then.
const READS: Duration = Duration::from_secs(2);
/// How long it may take to end a login at its service once the window is gone.
const ENDS_LOGIN: Duration = Duration::from_secs(18);
/// How long the engine may outlive the window. It is more than a session takes to end: Core gets
/// ten seconds, and the turn before it three.
const OUTLIVES: Duration = Duration::from_secs(20);

/// Why nothing more is heard of the window, where that is more than that it left.
static FAULT: Mutex<Option<String>> = Mutex::new(None);

/// The window's pipe, once it is off the streams that others use.
static PIPE: Mutex<Option<(File, File)>> = Mutex::new(None);

/// Runs before any thread. The pipe carries the person's yes to a command, so no command may
/// inherit either end of it, and nothing that is printed may get into it.
pub fn prepare() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() != Some(WINDOW.as_ref()) {
        return Ok(());
    }
    let null = File::open("/dev/null").context("open /dev/null")?;
    let own = |of: i32| {
        // SAFETY: it copies a descriptor, and the copy is owned here alone.
        unsafe {
            let own = libc::fcntl(of, libc::F_DUPFD_CLOEXEC, 3);
            ensure!(own >= 0, "no window is there");
            Ok(File::from_raw_fd(own))
        }
    };
    let pipe = (own(0)?, own(1)?);
    // SAFETY: each call takes descriptors that are open, and the set is filled before it is used.
    unsafe {
        // The window takes its signals on a thread of its own and so blocks them, which its children
        // inherit. Here they have to reach this process, and every command that it starts.
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        let let_in = libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        ensure!(let_in == 0, "let the signals in");
        ensure!(libc::dup2(null.as_raw_fd(), 0) == 0, "let go of the input");
        // What is printed by mistake goes where errors do.
        ensure!(libc::dup2(2, 1) == 1, "let go of the output");
    }
    *PIPE.lock().unwrap_or_else(PoisonError::into_inner) = Some(pipe);
    Ok(())
}

/// Whether this process is the engine of a window.
pub fn is_engine() -> bool {
    PIPE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

/// What the window wants next. `None` once it is gone, or said something that is no message.
type Ups = mpsc::UnboundedReceiver<Up>;

/// To the window, in order.
#[derive(Clone)]
struct Downs(mpsc::UnboundedSender<Down>);

impl Downs {
    fn say(&self, down: Down) {
        // A window that is gone is noticed by its own end of the pipe.
        let _ = self.0.send(down);
    }
}

/// Reads what the window says until it is gone, on a thread of its own: a start can keep every
/// other one busy.
fn listen(from: File) -> anyhow::Result<Ups> {
    let (ups, heard) = mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("skel-window-in".into())
        .spawn(move || {
            let mut from = BufReader::new(from);
            loop {
                match window::read::<Up>(&mut from, window::MOST_UP) {
                    Ok(Some(up)) => {
                        if ups.send(up).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        fault(format!("what the window said is no message: {err}"));
                        break;
                    }
                }
            }
            drop(ups);
            // The session ends by itself now. Should anything keep it from that, nobody is left
            // to notice.
            std::thread::sleep(OUTLIVES);
            complain("skel: the session did not end after its window closed");
            // SAFETY: it ends this process, whatever the other threads do or hold.
            unsafe { libc::_exit(1) };
        })
        .context("listen to the window")?;
    Ok(heard)
}

/// Remembers what was wrong, for the session's last word. It is said on the error output too, which
/// can be gone by now.
fn fault(why: String) {
    complain(&format!("skel: {why}"));
    FAULT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert(why);
}

/// Writes to the window on a thread of its own, so that a window that hangs cannot hold up a
/// session. The receiver hears when all is written.
fn speak(to: File) -> anyhow::Result<(Downs, std::sync::mpsc::Receiver<()>)> {
    let (downs, mut said) = mpsc::unbounded_channel();
    let (done, written) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("skel-window-out".into())
        .spawn(move || {
            let mut to = BufWriter::new(to);
            while let Some(down) = said.blocking_recv() {
                let mut is_last = matches!(down, Down::Over { .. });
                let mut told = window::write(&mut to, &down);
                // More may wait already, which goes with it.
                while told.is_ok()
                    && !is_last
                    && let Ok(down) = said.try_recv()
                {
                    is_last = matches!(down, Down::Over { .. });
                    told = window::write(&mut to, &down);
                }
                // Whatever is still said by something that ends later is for nobody.
                if told.and_then(|()| to.flush()).is_err() || is_last {
                    break;
                }
            }
            let _ = done.send(());
        })
        .context("speak to the window")?;
    Ok((Downs(downs), written))
}

/// The whole life of an engine.
pub async fn serve(paths: Arg0DispatchPaths) -> anyhow::Result<()> {
    let pipe = PIPE.lock().unwrap_or_else(PoisonError::into_inner).take();
    let (from, to) = pipe.context("no window is there")?;
    let (downs, written) = speak(to)?;
    let mut ups = listen(from)?;
    downs.say(Down::Hello(Hello::new(env!("CARGO_PKG_VERSION"))));
    let opened = match greeted(&mut ups).await {
        Ok(true) => desk(&mut ups, &downs).await,
        Ok(false) => Ok(None),
        Err(err) => Err(err),
    };
    let result = match opened {
        // The window only had questions.
        Ok(None) => return Ok(()),
        Ok(Some(open)) => match Args::of_window(&open) {
            Ok(args) => {
                let mut front = Front::new(ups, downs.clone(), &open.profile);
                front.home = find_codex_home().ok();
                Box::pin(crate::session(args, paths, Some(front))).await
            }
            Err(err) => Err(err),
        },
        Err(err) => Err(err),
    };
    let exit = result.as_ref().err().map(Exit::of);
    let (code, error) = exit.map_or((0, None), |exit| (exit.code, exit.error));
    let fault = FAULT.lock().unwrap_or_else(PoisonError::into_inner).take();
    let error = fault.or(error);
    downs.say(Down::Over { code, error });
    drop(downs);
    // The session may still hold the other end for a moment, but not after this.
    let _ = tokio::task::spawn_blocking(move || written.recv_timeout(READS)).await;
    result
}

/// Whether the window said hello, in the words of the same protocol.
async fn greeted(ups: &mut Ups) -> anyhow::Result<bool> {
    match ups.recv().await {
        None => Ok(false),
        Some(Up::Hello(hello)) => match hello.refusal() {
            None => Ok(true),
            Some(why) => anyhow::bail!("{why}"),
        },
        Some(_) => anyhow::bail!("the window did not say hello"),
    }
}

/// Answers the window's questions, one after the other, until it opens a session or is gone.
async fn desk(ups: &mut Ups, downs: &Downs) -> anyhow::Result<Option<Open>> {
    let home = find_codex_home()?;
    // This process has the values of these from the file, also once they are gone from it.
    let began = key_file::names(&home);
    let mut waiting = VecDeque::new();
    loop {
        let up = match waiting.pop_front() {
            Some(up) => up,
            None => match ups.recv().await {
                Some(up) => up,
                None => return Ok(None),
            },
        };
        if let Up::Open(open) = up {
            return Ok(Some(open));
        }
        // Stops what an answer runs once nobody waits for it.
        let gone = Arc::new(AtomicBool::new(false));
        let answer = async {
            Ok::<_, anyhow::Error>(match &up {
                Up::Look { folder, most } => {
                    Down::Home(look(&home, folder.as_deref(), *most).await?)
                }
                Up::Check { profile } => Down::Standing {
                    profile: profile.clone(),
                    standing: standing(&home, profile, &began, Arc::clone(&gone)).await,
                },
                Up::Models { profile } => Down::Models {
                    profile: profile.clone(),
                    models: match profile.parse() {
                        Ok(name) => models::of(&home, &name).await.unwrap_or_default(),
                        Err(_) => vec![],
                    },
                },
                Up::Trees => Down::Trees(trees(&home).await?),
                Up::Clear { trees } => clear(&home, trees).await?,
                Up::Size {
                    profile,
                    model,
                    tokens,
                } => Down::Sized {
                    profile: profile.clone(),
                    why: (save_size(&home, profile, model, *tokens).await)
                        .err()
                        .map(|why| format!("{why:#}")),
                },
                Up::Search => Down::Found(init::search().await?),
                Up::Add(wanted) => Down::Added(init::add(&home, wanted).await),
                Up::SignIn { profile } => {
                    let done = sign_in(&home, profile, Arc::clone(&gone)).await;
                    told(profile, done)
                }
                Up::Tidy { id, what } => Down::Tidied {
                    id: id.clone(),
                    why: tidy::tidy(&home, id, what)
                        .await
                        .err()
                        .map(|why| format!("{why:#}")),
                },
                Up::Archived { most } => tidy::archived(&home, (*most).clamp(1, MOST)).await?,
                Up::Key { profile, key } => told(profile, save_key(&home, profile, &key.0).await),
                Up::SignOut {
                    profile,
                    login,
                    label,
                } => left(
                    profile,
                    sign_out(&home, profile, *login, label.as_deref()).await,
                ),
                Up::Forget { profile, key } => left(profile, forget_key(&home, profile, key).await),
                Up::Find { words } => Down::Saying(sessions::saying(&home, words).await?),
                Up::Spend { days } => Down::Spending(spending::of(&home, *days).await?),
                Up::Export { session, file } => {
                    let done = export::conversation(&home, session, file).await;
                    Down::Exported {
                        why: done.err().map(|why| format!("{why:#}")),
                    }
                }
                Up::Open(_)
                | Up::Hello(_)
                | Up::Do { .. }
                | Up::Compare { .. }
                | Up::Bring { .. }
                | Up::Undo { .. }
                | Up::Commit { .. }
                | Up::Switch { .. }
                | Up::Points { .. }
                | Up::Back { .. }
                | Up::Restore { .. } => {
                    anyhow::bail!("the window said something out of turn")
                }
            })
        };
        tokio::pin!(answer);
        loop {
            tokio::select! {
                answer = &mut answer => {
                    downs.say(answer?);
                    break;
                }
                more = ups.recv() => match more {
                    Some(more) => waiting.push_back(more),
                    None => {
                        gone.store(true, Ordering::SeqCst);
                        // A login that is gone from here is still to be ended at its service.
                        let most = match &up {
                            Up::SignOut { .. } => ENDS_LOGIN,
                            _ => READS,
                        };
                        let _ = tokio::time::timeout(most, &mut answer).await;
                        return Ok(None);
                    }
                },
            }
        }
    }
}

/// What there is to open.
async fn look(home: &AbsolutePathBuf, folder: Option<&Path>, most: usize) -> anyhow::Result<Home> {
    let (mut profiles, mut settings) = (vec![], vec![]);
    for name in config::profile_names(home) {
        let mut profile = Profile {
            name: name.to_string(),
            ..Profile::default()
        };
        match config::peek(home, &name).await {
            Ok(own) => {
                let provider = config::own_provider(&own);
                let called = provider.map(|own| own.name.clone());
                let called = called.filter(|own| !own.trim().is_empty());
                profile.key = provider.and_then(|own| own.env_key.clone());
                profile.confirms = confirms(&own);
                profile.provider = called.or(own.model_provider.clone());
                profile.model = own.model.clone();
                settings.push(own);
            }
            Err(err) => profile.fault = Some(format!("{err:#}")),
        }
        profiles.push(profile);
    }
    let found = sessions::find(home, folder, None, most.clamp(1, MOST)).await?;
    let mut saved = found.saved.clone();
    let listed: HashSet<_> = saved.iter().map(|(own, _)| own.thread_id).collect();
    let mut pinned = tidy::pinned(home, folder).await;
    pinned.retain(|(own, _)| !listed.contains(&own.thread_id));
    saved.append(&mut pinned);
    let sessions = saved.into_iter().map(|own| {
        let busy = found.state(home, &own.0.thread_id).is_some();
        listed_as(own, busy)
    });
    Ok(Home {
        offers: services::offers(&settings),
        profiles,
        sessions: sessions.collect(),
        more: found.more,
        archived: tidy::has_archived(home),
    })
}

fn confirms(own: &ConfigToml) -> Confirms {
    let provider = own.model_provider.as_deref();
    provider.map_or(Confirms::Nothing, config::confirms)
}

/// How the account of `profile` stands. The session's own checks come again when it opens, and
/// this takes the place of none. `began` are the variables that `.env` had as this process began.
async fn standing(
    home: &AbsolutePathBuf,
    profile: &str,
    began: &HashSet<String>,
    gone: Arc<AtomicBool>,
) -> Standing {
    let unknown = |why: String| Standing::Unknown { why };
    let Ok(name) = profile.parse::<ProfileV2Name>() else {
        return unknown("this is not a valid profile name".into());
    };
    let own = match config::peek(home, &name).await {
        Ok(own) => own,
        Err(err) => return unknown(format!("{err:#}")),
    };
    let asked = match confirms(&own) {
        Confirms::TeamCredits => tokio::task::spawn_blocking(move || claude::standing(&gone)).await,
        Confirms::ChatgptAccount => {
            let home = home.to_path_buf();
            tokio::task::spawn_blocking(move || {
                chatgpt::standing(&home).unwrap_or_else(|err| Standing::Unknown {
                    why: format!("{err:#}"),
                })
            })
            .await
        }
        // Skel turns its credits off itself, so there is nothing to confirm.
        Confirms::Nothing if own.model_provider.as_deref() == Some(config::ANTIGRAVITY) => {
            tokio::task::spawn_blocking(move || crate::antigravity::standing(&gone)).await
        }
        Confirms::Nothing => {
            let key = config::own_provider(&own).and_then(|own| own.env_key.clone());
            let Some(key) = key else {
                return Standing::None {
                    missing: None,
                    saved: false,
                };
            };
            let saved = key_file::names(home).contains(&key);
            // The next engine has one that was saved since, and none that was removed.
            let set = saved || !began.contains(&key) && config::missing_key(&own).is_none();
            return Standing::None {
                missing: (!set).then_some(key),
                saved,
            };
        }
    };
    asked.unwrap_or_else(|err| unknown(format!("the check failed: {err}")))
}

/// What the window hears of a sign-in or a key.
fn told(profile: &str, done: anyhow::Result<Standing>) -> Down {
    let profile = profile.to_string();
    match done {
        Ok(standing) => Down::Standing { profile, standing },
        Err(err) => Down::Refused {
            profile,
            why: format!("{err:#}"),
        },
    }
}

/// What the window hears once a login or a key should be gone.
fn left(profile: &str, done: anyhow::Result<Option<String>>) -> Down {
    let profile = profile.to_string();
    match done {
        Ok(note) => Down::Left { profile, note },
        Err(err) => Down::Refused {
            profile,
            why: format!("{err:#}"),
        },
    }
}

const CHANGED: &str = "The profile has changed since. Check it, and try again";

/// Signs out of the account of `profile`, which others can share.
async fn sign_out(
    home: &AbsolutePathBuf,
    profile: &str,
    login: Confirms,
    label: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let own = config::peek(home, &named(profile)?).await?;
    ensure!(confirms(&own) == login, CHANGED);
    match login {
        Confirms::ChatgptAccount => Ok(chatgpt::sign_out(home, label).await?.map(Into::into)),
        Confirms::TeamCredits => {
            let done = tokio::task::spawn_blocking(claude::sign_out).await;
            Ok(done.context("the sign-out failed")??.map(Into::into))
        }
        Confirms::Nothing => anyhow::bail!("This profile has no login"),
    }
}

/// Removes the key of `profile` from where [`save_key`] puts it.
async fn forget_key(
    home: &AbsolutePathBuf,
    profile: &str,
    key: &str,
) -> anyhow::Result<Option<String>> {
    let own = config::peek(home, &named(profile)?).await?;
    let name = config::own_provider(&own).and_then(|own| own.env_key.as_deref());
    ensure!(
        name.context("This profile does not use an API key")? == key,
        CHANGED
    );
    key_file::remove(home, key)?;
    Ok(None)
}

/// Has the person sign in with their browser, for as long as the window is there.
async fn sign_in(
    home: &AbsolutePathBuf,
    profile: &str,
    gone: Arc<AtomicBool>,
) -> anyhow::Result<Standing> {
    let own = config::peek(home, &named(profile)?).await?;
    match confirms(&own) {
        Confirms::ChatgptAccount => chatgpt::sign_in(home, Arc::clone(&gone)).await?,
        Confirms::TeamCredits => {
            let gone = Arc::clone(&gone);
            let done = tokio::task::spawn_blocking(move || claude::sign_in(&gone)).await;
            done.context("the sign-in failed")??;
        }
        Confirms::Nothing => anyhow::bail!("This profile has no login"),
    }
    Ok(standing(home, profile, &HashSet::new(), gone).await)
}

/// Saves the key of `profile`. Which variable it is for is in the profile, and not for the window to
/// say.
async fn save_key(home: &AbsolutePathBuf, profile: &str, key: &str) -> anyhow::Result<Standing> {
    let own = config::peek(home, &named(profile)?).await?;
    let name = config::own_provider(&own).and_then(|own| own.env_key.as_deref());
    key_file::save(
        home,
        name.context("This profile does not use an API key")?,
        key,
    )?;
    // The next engine reads it as it starts. This one has the variables that it began with.
    Ok(Standing::None {
        missing: None,
        saved: true,
    })
}

/// The worktrees that Skel made. Their sizes take a while, so the rest waits for them elsewhere.
async fn trees(home: &AbsolutePathBuf) -> anyhow::Result<Trees> {
    let mut all = Trees::default();
    for (folder, spare) in prune::trees(home).await? {
        // A name that cannot be told whole could stand for another folder.
        let name = folder.to_str().map(str::to_owned);
        match (name, spare) {
            (Some(folder), Ok(own)) => all.spare.push(Tree {
                size: prune::size(&own.folder),
                of: own.repository().display().to_string(),
                branch: own.branch,
                commit: own.commit,
                ignored: own.ignored,
                folder,
            }),
            (None, Ok(_)) => all.kept.push((
                folder.display().to_string(),
                "its name is not plain text".into(),
            )),
            (_, Err(why)) => all
                .kept
                .push((folder.display().to_string(), format!("{why:#}"))),
        }
    }
    Ok(all)
}

/// Removes those worktrees that can still go.
async fn clear(home: &AbsolutePathBuf, trees: &[(String, String)]) -> anyhow::Result<Down> {
    let wanted = trees
        .iter()
        .map(|(own, commit)| (own.into(), commit.clone()));
    let wanted: Vec<_> = wanted.collect();
    let (mut gone, mut freed, mut stayed) = (0, 0, vec![]);
    for (folder, done) in prune::clear(home, &wanted).await? {
        match done {
            Ok(size) => (gone, freed) = (gone + 1, freed + size),
            Err(why) => stayed.push((folder.display().to_string(), format!("{why:#}"))),
        }
    }
    Ok(Down::Cleared {
        gone,
        freed,
        stayed,
    })
}

/// Writes the size of the context into the file of `profile`, and leaves the rest as it is.
async fn save_size(
    home: &AbsolutePathBuf,
    profile: &str,
    model: &str,
    tokens: i64,
) -> anyhow::Result<()> {
    ensure!(
        (1024..=100_000_000).contains(&tokens),
        "Enter a number of tokens, such as 32768"
    );
    let name = named(profile)?;
    let own = config::peek(home, &name).await?;
    ensure!(
        own.model.as_deref() == Some(model),
        "The profile {profile} is for another model now"
    );
    let edit = ConfigEdit::SetPath {
        segments: vec!["model_context_window".into()],
        value: toml_edit::value(tokens),
    };
    ConfigEditsBuilder::for_config_path(&resolve_profile_v2_config_path(home, &name))
        .with_edits([edit])
        .apply()
        .await
}

fn named(profile: &str) -> anyhow::Result<ProfileV2Name> {
    let name = profile.parse::<ProfileV2Name>();
    name.context("this is not a valid profile name")
}

impl Args {
    /// What the command line would say for this session. Everything that is checked of a command
    /// line is checked of these too.
    fn of_window(open: &Open) -> anyhow::Result<Self> {
        ensure!(
            open.folder.is_absolute(),
            "the window named no folder for the session"
        );
        let resume = open.resume.as_deref().map(|id| {
            ThreadId::from_string(id)
                .map(|thread_id| Command::Resume {
                    take_over: false,
                    confirm_legacy_route: false,
                    // The window asks this itself.
                    confirm_cut_off: false,
                    thread_id: Some(thread_id),
                    prompt: None,
                })
                .context("the window named no session")
        });
        ensure!(
            open.fork.is_none()
                || open.resume.is_none() && open.worktree.is_none() && open.model.is_none(),
            "a session that continues another one already has its folder and its model"
        );
        ensure!(
            open.fork.is_some() || !open.aside,
            "the window named no session that this one is beside"
        );
        let fork = open.fork.as_ref().map(|own| {
            let from =
                ThreadId::from_string(&own.session).context("the window named no session")?;
            anyhow::Ok(crate::Fork {
                from,
                before: own.before.clone(),
                aside: open.aside,
            })
        });
        ensure!(
            open.resume.is_none() || open.worktree.is_none() && open.model.is_none(),
            "a saved session already has its folder and its model"
        );
        let profile = named(&open.profile)?;
        let worktree = open.worktree.as_deref();
        let worktree = worktree.map(|words| worktree::fresh(words, &open.folder));
        Ok(Self {
            profile: Some(profile),
            worktree: worktree.transpose()?,
            cd: Some(open.folder.clone()),
            picked: open.model.clone(),
            fork: fork.transpose()?,
            read_only: open.aside,
            verified_credits_disabled: open.team_credits_disabled,
            verified_chatgpt_account: open.chatgpt_account.clone(),
            command: resume.transpose()?,
            ..<Self as clap::Parser>::try_parse_from(["skel"])?
        })
    }
}

/// The window as the session has it, in the place of a terminal.
pub struct Front {
    ups: Option<Ups>,
    downs: Downs,
    run: Run,
    profile: String,
    /// Whether Claude Code answers in it.
    claude: bool,
    /// Where the person's panels are. Without it there are none.
    home: Option<AbsolutePathBuf>,
    /// The panels, once the session is there.
    panels: Option<Arc<Mutex<Panels>>>,
    /// The session's files are on another machine.
    away: bool,
    /// Set once nobody waits for what Git says any more.
    stop: Arc<AtomicBool>,
}

impl Drop for Front {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Front {
    fn new(ups: Ups, downs: Downs, profile: &str) -> Self {
        Self {
            ups: Some(ups),
            downs,
            run: Run(uuid::Uuid::new_v4().to_string()),
            profile: profile.into(),
            claude: false,
            home: None,
            panels: None,
            away: false,
            stop: Arc::default(),
        }
    }

    /// The provider that the session's settings came to.
    pub fn uses(&mut self, provider: &str) {
        self.claude = provider == config::CLAUDE;
    }

    /// Whether the session has its commands and files on another machine.
    pub fn works_away(&mut self, away: bool) {
        self.away = away;
    }

    /// Returns once the window is gone, while the session still starts. What the window asks of a
    /// session that is not there yet ends it too.
    pub async fn gone(&mut self) {
        if let Some(ups) = &mut self.ups {
            let _ = ups.recv().await;
            self.ups = None;
        }
    }

    /// The session is there. From now on `send` gets what the window wants, but for the answers
    /// about panels, which no turn waits for.
    pub fn open(
        &mut self,
        mut session: Session,
        budget: Option<Arc<Budget>>,
        send: impl Fn(Request) + Send + 'static,
    ) {
        let home = self.home.as_ref();
        let found = home.map(|home| Panels::look(home, &mut session, budget));
        let home = home.map(AbsolutePathBuf::to_path_buf);
        let work = work::Worker::new(&session, home, self.away, Arc::clone(&self.stop));
        let (jobs, asked) = mpsc::unbounded_channel();
        tokio::spawn(work.serve(asked, self.downs.clone()));
        self.downs.say(Down::Opened {
            run: self.run.clone(),
            session: Box::new(session),
        });
        if let Some((panels, told)) = found {
            told.into_iter().for_each(|down| self.downs.say(down));
            self.panels = Some(Arc::new(Mutex::new(panels)));
        }
        let (panels, downs) = (self.panels.clone(), self.downs.clone());
        let (ups, run) = (self.ups.take(), self.run.clone());
        let stop = Arc::clone(&self.stop);
        tokio::spawn(async move {
            if let Some(mut ups) = ups {
                while let Some(up) = ups.recv().await {
                    match wanted(up, &run) {
                        Wanted::Request(request) => {
                            let panels = panels.as_ref();
                            if !panels.is_some_and(|own| about_a_panel(own, &downs, &request)) {
                                send(request);
                            }
                        }
                        Wanted::Work(job) => {
                            let _ = jobs.send(job);
                        }
                        Wanted::Stale => {}
                        Wanted::Nonsense => {
                            fault("the window said something out of turn".into());
                            break;
                        }
                    }
                }
            }
            stop.store(true, Ordering::SeqCst);
            send(Request::Lost);
        });
    }

    pub fn send(&self, event: Event) {
        let account = match &event {
            Event::Error { text, .. } if self.claude => claude::told(text),
            _ => None,
        };
        let usage = match &event {
            Event::Usage(usage) => Some(*usage),
            _ => None,
        };
        self.downs.say(Down::Event(event));
        if let Some(standing) = account {
            let profile = self.profile.clone();
            self.downs.say(Down::Standing { profile, standing });
        }
        if let (Some(usage), Some(panels)) = (usage, &self.panels) {
            // Locked until it is said, so that a panel sees one after the other.
            let mut panels = panels::lock(panels);
            let told = panels.used(usage).into_iter();
            told.for_each(|down| self.downs.say(down));
        }
    }
}

/// Takes `request` if it is the person's answer about a panel, and says whether it was. Anything
/// else is for the session, an answer about another extension too.
fn about_a_panel(panels: &Arc<Mutex<Panels>>, downs: &Downs, request: &Request) -> bool {
    let Request::Extension { id, digest, allow } = request else {
        return false;
    };
    let (id, allow) = (*id, *allow);
    let Some(name) = panels::lock(panels).answered(id, allow) else {
        return false;
    };
    if allow {
        let (panels, downs, digest) = (Arc::clone(panels), downs.clone(), digest.clone());
        // Nothing else that the person wants waits for the disk.
        tokio::task::spawn_blocking(move || {
            Panels::approve(&panels, &name, (id, &digest), |down| downs.say(down));
        });
    }
    true
}

#[derive(Debug, PartialEq, Eq)]
enum Wanted {
    Request(Request),
    /// Something about the work in the folder.
    Work(Job),
    /// It was meant for another engine.
    Stale,
    /// No window says this to a session.
    Nonsense,
}

/// What a session does with a word of the window.
fn wanted(up: Up, own: &Run) -> Wanted {
    match up {
        Up::Do { run, .. }
        | Up::Compare { run }
        | Up::Bring { run, .. }
        | Up::Undo { run, .. }
        | Up::Commit { run, .. }
        | Up::Switch { run, .. }
        | Up::Points { run }
        | Up::Back { run, .. }
        | Up::Restore { run, .. }
            if run != *own =>
        {
            Wanted::Stale
        }
        Up::Compare { .. } => Wanted::Work(Job::Compare),
        Up::Bring { digest, .. } => Wanted::Work(Job::Bring(digest)),
        Up::Undo { changes, .. } => Wanted::Work(Job::Undo(changes)),
        Up::Commit { commit, .. } => Wanted::Work(Job::Commit(commit)),
        Up::Switch { head, branch, .. } => Wanted::Work(Job::Switch { head, branch }),
        Up::Points { .. } => Wanted::Work(Job::Points),
        Up::Back { turn, .. } => Wanted::Work(Job::Back(turn)),
        Up::Restore { turn, digest, .. } => Wanted::Work(Job::Restore { turn, digest }),
        Up::Do { request, .. } => match request {
            Request::Say(_)
            | Request::Interrupt
            | Request::Compact
            | Request::Stop(_)
            | Request::Effort(_)
            | Request::ReadOnly(_)
            | Request::Answer { .. }
            | Request::Extension { .. }
            | Request::Quit => Wanted::Request(request),
            // A window starts another engine for another session, and alerts the person itself.
            Request::Alert(_)
            | Request::Resting(_)
            | Request::Anew
            | Request::Instead(_)
            | Request::Compare
            | Request::Sessions
            | Request::Lost => Wanted::Nonsense,
        },
        Up::Hello(_)
        | Up::Look { .. }
        | Up::Check { .. }
        | Up::Size { .. }
        | Up::Trees
        | Up::Clear { .. }
        | Up::Search
        | Up::Models { .. }
        | Up::Add(_)
        | Up::SignIn { .. }
        | Up::Key { .. }
        | Up::SignOut { .. }
        | Up::Forget { .. }
        | Up::Tidy { .. }
        | Up::Archived { .. }
        | Up::Find { .. }
        | Up::Spend { .. }
        | Up::Export { .. }
        | Up::Open(_) => Wanted::Nonsense,
    }
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
