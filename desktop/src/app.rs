//! The window's state and what changes it. How it is drawn is in `view`.

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use crate::toast::Unarchive;
use opencode_code_view::diff::DiffDocState;
use opencode_feature_find::Find;
use opencode_kit::model::Transcript;
use opencode_ui::palette::Pal;
use opencode_ui::popup::Popup;
use opencode_ui::popup::PopupHost;
use opencode_ui::prompt_history::Entry;
use opencode_ui::prompt_history::PromptHistory;
use opencode_ui::prompt_history::arrow_up;
use opencode_ui::toast::StatusToast;
use rune::ColorScheme;
use rune::Drag;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::LiveRegion;
use rune::Phase;
use rune::SelectionChange;
use rune::TextEdit;
use rune::TextHighlight;
use rune::Tx;
use rune::Waker;
use rune_kit::Highlight;
use rune_kit::diff::DiffAction;
use rune_kit::diff::DiffLine;
use rune_knobs::Knobs;
use session_view::ChangedFile;
use session_view::ViewState;
use session_view::composer::ComposerHost;
use session_view::detail::Activity;
use session_view::detail::Detail;
use session_view::detail::Placement;
use session_view::timeline::MessageFooterInfo;
use session_view::tools;
use session_view::turn_diff;
use session_view::working::Waiting;
use skel_events::Alert;
use skel_events::Request;
use skel_events::attention::Attention;
use skel_events::attention::Watch;
use skel_events::files::Files;
use skel_events::window::Add;
use skel_events::window::Added;
use skel_events::window::Confirms;
use skel_events::window::Down;
use skel_events::window::Home;
use skel_events::window::Listed;
use skel_events::window::MOST_UP;
use skel_events::window::Model;
use skel_events::window::Open;
use skel_events::window::Profile;
use skel_events::window::Run;
use skel_events::window::Server;
use skel_events::window::Standing;
use skel_events::window::Up;

use crate::card;
use crate::card::Took;
use crate::changes;
use crate::demo;
use crate::drafts;
use crate::drafts::Drafts;
use crate::engine;
use crate::engine::Engine;
use crate::engine::Word;
use crate::errand;
use crate::errand::Errand;
use crate::errand::Writes;
use crate::feed::FileCard;
use crate::kept;
use crate::keys;
use crate::names::Names;
use crate::news::News;
use crate::notes::Notes;
use crate::panel;
use crate::panel::Panel;
use crate::panel::State;
use crate::pasted::Pasted;
use crate::prefs;
use crate::prefs::Look;
use crate::prefs::Prefs;
use crate::program::Program;
use crate::prompts;
use crate::prompts::Prompts;
use crate::seen;
use crate::seen::Seen;
use crate::talk::Act;
use crate::talk::Talk;
use crate::turns::Turns;
use crate::words;
use crate::zoom;

#[path = "aside.rs"]
mod aside;
#[path = "beside.rs"]
mod beside;
#[path = "commit.rs"]
mod commit;
#[path = "folders.rs"]
mod folders;
#[path = "models.rs"]
mod models;
#[path = "offers.rs"]
mod offers;
#[path = "overview.rs"]
mod overview;
#[path = "past.rs"]
mod past;
#[path = "projects.rs"]
mod projects;
#[path = "review.rs"]
mod review;
#[path = "side_chat.rs"]
mod side_chat;
#[path = "tidy.rs"]
mod tidy;

pub use aside::Opened;
pub use beside::BODY;
pub use beside::Beside;
pub use beside::DIVIDER;
pub use beside::Holds;
use beside::Named;
pub use beside::Right;
pub use beside::STRIP;
pub use beside::TREE;
pub use beside::Tab as BesideTab;
pub use commit::BRANCH;
pub use commit::Commits;
pub use commit::MESSAGE;
pub use commit::committed_words;
pub use folders::FOLDERS;
pub use folders::Place;
pub use models::MODELS;
pub use models::Pick;
pub use offers::Found;
pub use offers::Offer;
pub use offers::PALETTE;
pub use offers::found_key;
pub use offers::offer_key;
pub use overview::Part;
pub use overview::parts;
pub use overview::stands;
pub use past::DAYS;
pub use past::EXPORT;
pub use past::POINTS;
pub use past::Past;
pub use past::point_key;
pub use projects::Listing;
pub use projects::Row;
pub use projects::Shelf;
pub use projects::asked;
pub use projects::fold_key;
pub use projects::new_key;
pub use projects::whole_key;
pub use review::FILE;
pub use review::FILES;
pub use review::Review;
pub use review::file_key;
pub use side_chat::ASK;
pub use side_chat::Chat;
pub use side_chat::Line;
pub use tidy::Tidies;

/// The most saved sessions that are listed.
pub const LISTED: usize = 100;
/// A list of more sessions than this has a filter.
const FEW: usize = 8;
/// The narrowest window that has room for the list of sessions beside a session.
pub const WIDE: f32 = 860.0;
/// The width of that list, and of the changes beside a session.
pub const SIDE: f32 = 264.0;

/// What the window shows in its middle.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// What to open.
    Home,
    /// The engine starts a session.
    Opening,
    Live,
    /// The session ended here. Why, where it was not the person who ended it.
    Over {
        why: Option<String>,
    },
}

/// Something the person has to say first.
#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    /// A turn runs, and would be stopped.
    Leave(Next),
    /// The model wrote a link, whose words can name another place than it opens.
    Link(String),
    /// Whether the work of a worktree goes into the person's checkout.
    BringBack,
    /// Whether what a turn did to a file is undone: the row in its card, and the file.
    Undo(String, String),
    /// Another name for a saved session.
    Rename(String),
    /// The size of the context of this profile's model.
    Size(String),
    /// Whether a saved session goes for good, and whether it is an archived one.
    Delete(Box<Listed>, bool),
    /// Where the session goes back to.
    Rewind,
    /// The file that the conversation is written to.
    Export,
    /// Whether the side chat in this tab ends, of which nothing is saved.
    EndChat(u64),
    /// What the keys do.
    Keys,
    /// Something that was pasted, by its number.
    Pasted(u64),
    /// The name that a message is kept under.
    KeepPrompt,
    /// Every action and session, by what is written.
    Palette,
    /// The folder of a new session.
    Folders,
    /// The model of a new session.
    Models,
    /// The settings, at the page that `App::tab` says.
    Settings,
}

/// A page of the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    General,
    Keys,
    Prompts,
    Providers,
    Archived,
    Usage,
    About,
}

impl Tab {
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Keys,
        Self::Prompts,
        Self::Providers,
        Self::Usage,
        Self::Archived,
        Self::About,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Keys => "Keys",
            Self::Prompts => "Prompts",
            Self::Providers => "Providers",
            Self::Archived => "Archived",
            Self::Usage => "Usage",
            Self::About => "About",
        }
    }
}

/// What comes after the session that is left.
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    Home,
    Open(Open),
    /// A session that is open here already.
    Bring(String),
    Quit,
}

/// What was asked of an engine that only answers questions.
#[derive(Debug, Default)]
pub enum Known<T> {
    #[default]
    Asked,
    Is(T),
    Failed(String),
}

/// What a session needs, as the person puts it together.
pub struct Form {
    pub folder: TextEdit,
    pub profile: Option<String>,
    /// The account that the person says has paid usage off: the profile, and the label it was shown
    /// with. For one session, and never kept.
    pub confirmed: Option<(String, Option<String>)>,
    /// The saved session to go on with.
    pub resume: Option<Listed>,
    /// The part of it that a new session begins with instead.
    pub fork: Option<skel_events::past::Fork>,
    /// A new session works in a Git worktree of its own.
    pub apart: bool,
    /// Its model, where that is not the profile's own, and how hard it thinks.
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Takes an alert and the name of the folder it is about, or `None` to take the last one back.
pub type Alerting = Box<dyn Fn(Option<(Alert, String)>)>;

pub struct App {
    pub knobs: Knobs,
    pub clock: f64,
    pub now_ms: i64,
    pub width: Cell<f32>,
    pub height: Cell<f32>,
    /// What the system's buttons take of the top row, from its left end. A Mac draws them there.
    pub inset: Cell<f32>,
    pub fit: zoom::Fit,
    pub view: ViewState,
    pub popup: Popup<App>,
    pub edit: TextEdit,
    /// What was pasted beside the words there.
    pub pasted: Pasted,
    /// The messages that are kept under a name. The name of a new one, why it was not taken, and the one
    /// that is about to be removed.
    pub prompts: Prompts,
    pub prompt_name: TextEdit,
    pub no_prompt: Option<String>,
    pub drops_prompt: Option<String>,
    /// The message that is dragged among those that wait: where it is now, and what it says.
    pub dragged: Option<(usize, String)>,
    /// The font that code is drawn in now.
    pub(crate) font: Option<String>,
    /// The shortcut that the next keys are for, and why the last ones were not taken.
    pub asks_key: Option<usize>,
    pub no_key: Option<(usize, String)>,
    /// The view of a session stays where it is while more is written.
    pub stays: bool,
    /// The bookmarks of every session.
    pub(crate) kept_marks: Seen,
    history: PromptHistory<String>,
    drafts: Drafts,
    /// What the person has seen of the changes, in every session.
    seen: Seen,
    pub prefs: Prefs,
    /// The blocks of code whose lines the person wrapped, or did not, against the settings.
    wraps: HashMap<String, bool>,
    pub toast: StatusToast<Unarchive>,
    prefs_file: Option<PathBuf>,
    /// What the file knows of them from this window.
    prefs_kept: RefCell<serde_json::Value>,
    /// How large the window is while it does not fill the screen, and whether that is remembered.
    pub sized: Cell<(f32, f32)>,
    keeps_size: bool,
    pub home_folder: Option<PathBuf>,
    /// Where the engine's program is, or why there is none.
    pub program: Result<Program, String>,
    pub wake: Option<Waker>,

    /// Answers questions, while there are any.
    desk: Option<Engine>,
    questions: usize,
    pub known: Known<Home>,
    /// The words that the listed sessions are narrowed to.
    pub filter: TextEdit,
    /// The model servers that run on this device, once somebody wants to know.
    pub servers: Option<Known<Vec<Server>>>,
    /// What the engine does for a profile now, and why the last such thing failed, with its profile.
    pub errand: Option<Errand>,
    pub refused: Option<(String, String)>,
    /// The key that the person writes, and for which profile they asked to.
    pub key: TextEdit,
    pub key_for: Option<String>,
    /// The profile whose login or key the person is asked to let go of.
    pub leaves: Option<String>,
    /// What the person still has to do after they signed out of a profile.
    pub after_leaving: Option<(String, String)>,
    /// What they write of a service to add, and where it goes once that form is gone.
    pub writes: Option<Writes>,
    pub lost: TextEdit,
    pub tab: Tab,
    /// The models of the profiles that were asked about.
    pub models: BTreeMap<String, Known<Vec<Model>>>,
    /// The effort that the session which opens begins with.
    first_effort: Option<String>,
    projects: projects::Projects,
    /// What is done with the saved sessions.
    pub tidies: Tidies,
    /// The model that a profile is being written for.
    pub adding: Option<Add>,
    /// Why the last one was not written.
    pub not_added: Option<String>,
    /// What to know of the profile that was added last, under its name.
    pub added: Option<(String, Vec<String>)>,
    /// The message box had this session's first message when the person started it.
    begins: bool,
    /// How the accounts stand that were asked about.
    pub standings: BTreeMap<String, Known<Standing>>,
    pub form: Form,

    /// Commits, earlier messages and sessions, and what is written for them.
    pub past: Past,

    /// The sessions that are open and not in front.
    asides: Vec<aside::Aside>,
    /// How many were opened, and which of them is in front.
    count: u64,
    order: u64,

    engine: Option<Engine>,
    pub stage: Stage,
    pub talk: Option<Talk>,
    /// The panels of the session that is open, and the program that runs their scripts.
    pub panels: Vec<Panel>,
    panel_program: Program,
    /// What was asked to be opened, to open it again.
    opened: Option<Open>,
    /// What a session that goes on was called in the list.
    pub name: Option<String>,
    /// The engine's last word on how its session ended.
    over: Option<(u8, Option<String>)>,
    /// The person ends the session, so its end is no news.
    leaving: bool,
    after: Option<Next>,
    pub dialog: Option<Dialog>,
    /// The files that an `@` can name, of the folder they are listed for.
    files: Files,
    files_of: Option<PathBuf>,
    listed: Option<mpsc::Receiver<(Vec<String>, Names)>>,
    /// The place of the mark in what `/` or `@` offers.
    pub offered: usize,
    /// The person closed that list.
    pub(crate) offers_closed: bool,
    /// What is written where every action and session is found, and the place of the mark there.
    pub palette: TextEdit,
    pub palette_at: usize,
    /// The folders that fit what is written there, while one is chosen.
    pub places: Vec<Place>,
    /// Why the system's dialog for a folder did not come.
    pub no_browse: Option<String>,

    /// What the person wrote is more than the engine takes at once.
    pub too_long: bool,
    /// What was written as a command and stays in the message box, and why nothing came of it.
    pub no_command: Option<(String, String)>,
    /// The question has the keys.
    pub card_has_keys: bool,
    /// The lines of the changes have them, or a comment there.
    pub lines_have_keys: bool,
    last_line: Option<DiffLine>,
    /// The person closed the list of keys, and the `?` that showed it is a message.
    keys_closed: bool,
    /// The form of a new session has not got the keys yet.
    arrives: bool,
    /// Every step is shown, and thoughts whole.
    pub unfolded: bool,
    /// What is looked for in the session.
    pub find: Find,
    /// Its bar was open when it was looked at last.
    pub finds: bool,
    /// What to do instead, where the person says no to a question.
    pub why: TextEdit,
    pub branch: Option<String>,
    /// The list of sessions is open; `None` leaves it to the window's width.
    pub side: Option<bool>,
    /// The right side is shown. The changes of the session are in it, unless `beside` has another
    /// tab in front.
    pub changes: bool,
    pub beside: Beside,
    pub right: Right,
    pub changes_shown: DiffDocState,
    /// The comments on them, and on answers, that are not sent.
    pub notes: Notes,
    /// The message of the person that they went to last.
    pub turns: Turns,
    /// Shows an alert in a folder on the desktop, or takes the last one back.
    pub alert: Option<Alerting>,
    watch: Watch,
    /// When the clock was at zero.
    began: Instant,
    title: String,
    focused: bool,
    /// Something lay over the session when it was looked at last.
    covered: bool,
    /// The window was wide when it was drawn last.
    was_wide: bool,
    /// The events of a made-up session that are yet to come, and when the next one does.
    coming: VecDeque<skel_events::Event>,
    next_comes: f64,
    /// The command that the turn waited for when it was looked at last.
    waited: Option<(String, String)>,
    /// The seconds that were shown last of the wait for a request that is sent again.
    counted: Option<u64>,
}

pub fn now_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| i64::try_from(now.as_millis()).unwrap_or(i64::MAX))
}

impl App {
    pub fn new(program: Result<Program, String>, folder: Option<PathBuf>) -> Self {
        let home_folder = std::env::var_os("HOME").map(PathBuf::from);
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let prefs_file = prefs::file(config, home_folder.as_deref());
        let prefs = Prefs::load(prefs_file.as_deref());
        keys::adopt(&prefs.keys);
        let seen_file = seen::file(
            std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
            home_folder.as_deref(),
        );
        let steps = prefs.steps;
        let folder = folder.or_else(|| last_folder(&prefs, home_folder.as_deref()));
        let folder = folder.map(|own| words::folder(&own, home_folder.as_deref()));
        Self {
            knobs: Knobs::default(),
            clock: 0.0,
            now_ms: now_ms(),
            width: Cell::new(1100.0),
            height: Cell::new(760.0),
            inset: Cell::new(0.0),
            fit: zoom::Fit::default(),
            view: ViewState::default(),
            popup: Popup::default(),
            edit: TextEdit::new(""),
            history: PromptHistory::default(),
            drafts: Drafts::new(drafts::file(
                std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
                home_folder.as_deref(),
            )),
            pasted: Pasted::default(),
            prompts: Prompts::load(prompts::file(prefs_file.as_deref())),
            prompt_name: TextEdit::new(""),
            no_prompt: None,
            drops_prompt: None,
            dragged: None,
            font: None,
            asks_key: None,
            no_key: None,
            stays: false,
            kept_marks: Seen::new(
                seen_file
                    .as_ref()
                    .map(|own| own.with_file_name("skel-desktop-bookmarks.json")),
            ),
            seen: Seen::new(seen_file),
            form: Form {
                folder: TextEdit::new(folder.unwrap_or_default()),
                profile: prefs.profile.clone(),
                confirmed: None,
                resume: None,
                fork: None,
                apart: prefs.apart,
                model: None,
                effort: None,
            },
            prefs_kept: RefCell::new(prefs.told()),
            sized: Cell::new(prefs.opens_at()),
            keeps_size: false,
            prefs,
            prefs_file,
            home_folder,
            program,
            wake: None,
            desk: None,
            questions: 0,
            known: Known::Asked,
            filter: TextEdit::new(""),
            servers: None,
            errand: None,
            refused: None,
            key: errand::no_key(),
            key_for: None,
            leaves: None,
            after_leaving: None,
            writes: None,
            lost: TextEdit::new(""),
            tab: Tab::default(),
            models: BTreeMap::new(),
            first_effort: None,
            projects: projects::Projects::default(),
            tidies: Tidies::default(),
            adding: None,
            not_added: None,
            added: None,
            begins: false,
            standings: BTreeMap::new(),
            past: Past::default(),
            asides: vec![],
            count: 0,
            order: 0,
            engine: None,
            stage: Stage::Home,
            talk: None,
            panels: vec![],
            panel_program: panel::program(),
            opened: None,
            name: None,
            over: None,
            leaving: false,
            after: None,
            dialog: None,
            files: Files::default(),
            files_of: None,
            listed: None,
            offered: 0,
            offers_closed: false,
            palette: TextEdit::new(""),
            palette_at: 0,
            places: vec![],
            no_browse: None,
            too_long: false,
            no_command: None,
            card_has_keys: false,
            lines_have_keys: false,
            last_line: None,
            keys_closed: false,
            arrives: true,
            unfolded: steps,
            wraps: HashMap::new(),
            toast: StatusToast::default(),
            find: Find::default(),
            finds: false,
            why: TextEdit::new(""),
            branch: None,
            side: None,
            changes: false,
            beside: Beside::default(),
            right: Right::default(),
            changes_shown: DiffDocState::new(vec![]),
            notes: Notes::default(),
            turns: Turns::default(),
            alert: None,
            watch: Watch::default(),
            began: Instant::now(),
            title: String::new(),
            focused: true,
            covered: false,
            was_wide: true,
            coming: VecDeque::new(),
            next_comes: 0.0,
            waited: None,
            counted: None,
        }
    }

    /// Shows a made-up session, of which `coming` turns come in while it is looked at.
    pub fn show_demo(&mut self, shown: usize, coming: usize) {
        let session = demo::session();
        let mut talk = Talk::new(Run("demo".into()), session, self.now_ms);
        for event in (0..shown).flat_map(demo::turn) {
            talk.happened(event, self.now_ms);
        }
        talk.feed.settle();
        talk.compares(demo::compared(shown));
        self.talk = Some(talk);
        self.stage = Stage::Live;
        self.known = Known::Is(demo::home(self.now_ms));
        self.coming = (shown..shown + coming).flat_map(demo::turn).collect();
    }

    fn come(&mut self, tx: &mut Tx) -> bool {
        if self.coming.is_empty() {
            return false;
        }
        tx.wake_at(self.next_comes);
        if self.clock < self.next_comes {
            return false;
        }
        self.next_comes = self.clock + 0.02;
        tx.wake_at(self.next_comes);
        if let (Some(event), Some(talk)) = (self.coming.pop_front(), &mut self.talk) {
            talk.happened(event, self.now_ms);
            talk.feed.settle();
        }
        true
    }

    /// Tells of a command that takes long, as soon as it does.
    fn wait_for_command(&mut self, tx: &mut Tx) -> bool {
        let feed = self.talk.as_ref().map(|talk| &talk.feed);
        if let Some(left) = feed.and_then(|feed| feed.long_in(self.now_ms)) {
            tx.wake_at(self.clock + left as f64 / 1000.0);
        }
        // While every step is shown, so is what it prints.
        let feed = feed.filter(|_| !self.unfolded);
        let waits = feed.and_then(|feed| feed.waits_for(self.now_ms));
        let changed = waits != self.waited;
        self.waited = waits;
        changed
    }

    /// The command that the turn waits for, and the last line that it printed.
    pub fn waited(&self) -> Option<&(String, String)> {
        self.waited.as_ref()
    }

    /// Keeps the seconds going until a request is sent again.
    fn count_down(&mut self, tx: &mut Tx) -> bool {
        let left = self
            .talk
            .as_ref()
            .and_then(|talk| talk.retry(self.now_ms)?.1);
        let left = left.map(|left| u64::try_from(left.as_millis()).unwrap_or(u64::MAX));
        if let Some(left) = left.filter(|left| *left > 0) {
            // Until the second that is shown is over.
            let next = (left - 1) % 1000 + 1;
            tx.wake_at(self.clock + next as f64 / 1000.0);
        }
        let shown = left.map(|left| left.div_ceil(1000));
        std::mem::replace(&mut self.counted, shown) != shown
    }

    pub fn dark(&self, system: bool) -> bool {
        match self.prefs.look {
            Look::System => system,
            Look::Light => false,
            Look::Dark => true,
        }
    }

    /// How long the question in front waits, in words, from a minute on.
    pub fn asked_for(&self) -> Option<String> {
        let since = self.talk.as_ref()?.cards.front()?.since;
        let minutes = self.now_ms.saturating_sub(since) / 60_000;
        (minutes > 0).then(|| match minutes {
            1..60 => format!("{minutes} min"),
            _ => format!("{} h {} min", minutes / 60, minutes % 60),
        })
    }

    /// Draws that anew when it is a minute more.
    fn count_wait(&self, tx: &mut Tx) {
        let card = self.talk.as_ref().and_then(|talk| talk.cards.front());
        if let Some(card) = card {
            let over = self.now_ms.saturating_sub(card.since).rem_euclid(60_000);
            tx.wake_at(self.clock + (60_000 - over) as f64 / 1000.0);
        }
    }

    pub fn wide(&self) -> bool {
        self.width.get() >= WIDE
    }

    pub fn side_open(&self) -> bool {
        self.side.unwrap_or(self.wide())
    }

    pub fn toggle_side(&mut self, tx: &mut Tx) {
        let opens = !self.side_open();
        self.hold_line(tx);
        self.side = Some(opens);
        // The keys go to what a key opened, and to what lies on top.
        match opens {
            true if tx.by_keys() || !self.wide() => self.enter_side(tx.by_keys(), tx),
            false if tx.by_keys() || !self.wide() => self.leave_side(tx),
            _ => self.settle_filter(tx),
        }
        tx.instant();
    }

    /// Puts the keys in the list of sessions: where it is narrowed, or on the first of them that is
    /// shown.
    fn enter_side(&mut self, ring: bool, tx: &mut Tx) {
        self.edit.focused = false;
        if self.has_filter() {
            self.filter.focused = true;
            return tx.focus_when_shown(FILTER, ring);
        }
        let first = self.first_listed(&self.listing());
        tx.focus_when_shown(first.unwrap_or("new-session".into()), ring);
    }

    fn leave_side(&mut self, tx: &mut Tx) {
        self.filter.focused = false;
        match self.stage {
            Stage::Live => self.give_back_keys(tx),
            // The form has them again.
            _ => self.arrives = true,
        }
    }

    /// Whether the list opens `saved`. What was started without a profile's name is for the command
    /// line, which asks for consent.
    pub fn opens(&self, saved: &Listed) -> bool {
        let open = self.talk.as_ref().map(|talk| &talk.session.thread_id);
        saved.profile.is_some()
            && !saved.busy
            && open != Some(&saved.id)
            && !self.is_aside(&saved.id)
    }

    /// Whether the list has a filter: a long one, and any while someone writes there or has. What
    /// they type would go into the message if it went away under them.
    pub fn has_filter(&self) -> bool {
        let long = matches!(&self.known, Known::Is(home) if home.sessions.len() > FEW);
        self.side_open() && (long || self.filter.focused || !self.filter.text.is_empty())
    }

    /// A filter that is not drawn any more gives the keys back to the session, if there is one.
    fn settle_filter(&mut self, tx: &mut Tx) {
        if self.filter.focused && !self.has_filter() {
            self.filter.focused = false;
            if self.stage == Stage::Live {
                self.focus(tx);
            }
        }
    }

    /// Lists every session again. The keys stay where the filter is written.
    pub fn clear_filter(&mut self, tx: &mut Tx) {
        self.filter = TextEdit::new("");
        self.filter.focused = true;
        tx.focus_when_shown(FILTER, false);
        tx.instant();
    }

    /// Escape where the filter is written: it empties that first. With nothing in it, the keys
    /// go back to the session, if there is one.
    pub fn leave_filter(&mut self, tx: &mut Tx) -> bool {
        if self.filter.is_composing() {
            return false;
        }
        if !self.filter.text.is_empty() {
            self.clear_filter(tx);
            return true;
        }
        // A list that lies over the session is closed by this key.
        if !self.wide() || self.stage != Stage::Live {
            return false;
        }
        self.filter.focused = false;
        self.focus(tx);
        true
    }

    /// Whether something lies over the session, and with it over a question there.
    pub fn covered(&self) -> bool {
        self.dialog.is_some()
            || self.popup.is_open()
            || self.view.diagram.is_open()
            || self.view.media.viewing.is_some()
            || !self.wide() && self.side_open()
            || self.over()
    }

    /// Takes away the sides that lie over the session. In a wide window the right one stands beside
    /// it then.
    pub fn uncover(&mut self, tx: &mut Tx) {
        match self.over() {
            // It stays, and its lines get another width.
            true if self.wide() => self.hold_line(tx),
            true => self.leave_tab(tx),
            false => {}
        }
        self.take_cover();
    }

    fn take_cover(&mut self) {
        self.beside.whole = false;
        if !self.wide() {
            self.changes = false;
            self.side = self.side.filter(|open| !open);
        }
    }

    /// The window was drawn anew. Where the sides begin to lie over the session, or no longer do,
    /// what had the keys can be covered, or be drawn in another place. Then they go to what lies on
    /// top, or lay there.
    pub fn laid_out(&mut self, tx: &mut Tx) {
        let wide = self.wide();
        if std::mem::replace(&mut self.was_wide, wide) == wide || tx.focused().is_some() {
            return tx.live_only();
        }
        match () {
            () if self.side == Some(true) => self.enter_side(true, tx),
            () if self.changes => self.enter_beside(tx),
            () => self.leave_side(tx),
        }
        tx.instant();
    }

    // ---- questions -------------------------------------------------------------------------

    pub fn start(&self) -> Result<Engine, String> {
        let program = self.program.as_ref().map_err(Clone::clone)?;
        let wake = self.wake.clone().ok_or("The window isn't ready yet")?;
        Engine::start(program, wake)
            .map_err(|err| format!("Couldn't start {}: {err}", program.path().display()))
    }

    fn question(&mut self, up: Up) -> Result<(), String> {
        if self.desk.is_none() {
            self.desk = Some(self.start()?);
            self.questions = 0;
        }
        if let Some(desk) = &self.desk {
            desk.say(up);
            self.questions += 1;
        }
        Ok(())
    }

    /// Looks what there is to open.
    pub fn look(&mut self) {
        let up = Up::Look {
            folder: None,
            most: LISTED,
        };
        if let Err(why) = self.question(up) {
            self.known = Known::Failed(why);
        } else if matches!(self.known, Known::Failed(_)) {
            self.known = Known::Asked;
        }
    }

    /// Asks how the account of `profile` stands.
    pub fn check(&mut self, profile: &str) {
        let up = Up::Check {
            profile: profile.into(),
        };
        let asked = match self.question(up) {
            Ok(()) => Known::Asked,
            Err(why) => Known::Failed(why),
        };
        self.standings.insert(profile.into(), asked);
    }

    /// Looks which model servers run on this device.
    pub fn search(&mut self) {
        self.servers = Some(match self.question(Up::Search) {
            Ok(()) => Known::Asked,
            Err(why) => Known::Failed(why),
        });
    }

    /// Asks how the accounts of all profiles stand: those that nobody asked about, or every one
    /// `again`.
    pub fn check_all(&mut self, again: bool) {
        let fits = |own: &&Profile| {
            own.fault.is_none() && (again || !self.standings.contains_key(&own.name))
        };
        let all: Vec<String> = self
            .profiles()
            .iter()
            .filter(fits)
            .map(|own| own.name.clone())
            .collect();
        for name in all {
            self.check(&name);
        }
    }

    // ---- the settings ----------------------------------------------------------------------

    pub fn open_settings(&mut self, tab: Tab, tx: &mut Tx) {
        let opens = self.dialog != Some(Dialog::Settings);
        self.dialog = Some(Dialog::Settings);
        self.tab = tab;
        self.edit.focused = false;
        self.filter.focused = false;
        if tab == Tab::Providers {
            self.check_all(false);
            if self.servers.is_none() {
                self.search();
            }
        }
        if tab == Tab::Archived {
            self.look_archived();
        }
        if tab == Tab::Usage {
            self.look_spending(self.past.days);
        }
        if opens {
            tx.focus_when_shown(format!("settings-{}", tab.name()), tx.by_keys());
        }
        tx.instant();
    }

    /// Nothing that was written there stays, a key least of all. A sign-in that waits for the browser
    /// goes on.
    pub fn close_settings(&mut self, tx: &mut Tx) {
        self.dialog = None;
        self.key = errand::no_key();
        self.key_for = None;
        self.leaves = None;
        self.after_leaving = None;
        self.leave_trees(tx);
        self.writes = None;
        self.not_added = None;
        self.asks_key = None;
        self.no_key = None;
        self.drops_prompt = None;
        match self.stage {
            Stage::Live => self.give_back_keys(tx),
            _ => self.arrives = true,
        }
        tx.instant();
    }

    pub fn set_steps(&mut self, shown: bool, tx: &mut Tx) {
        self.prefs.steps = shown;
        self.unfolded = shown;
        self.save_prefs();
        tx.instant();
    }

    pub fn set_minimal(&mut self, minimal: bool, tx: &mut Tx) {
        self.prefs.minimal = minimal;
        self.save_prefs();
        tx.instant();
    }

    /// Whether the list of sessions is of glass now. It is solid where anything asks for a plain ground.
    pub fn has_glass(&self, cx: &rune::Cx<Self>) -> bool {
        let plain = self.prefs.minimal
            || cx.system_reduced_transparency()
            || cx.system_increased_contrast()
            || cx.is_full_screen();
        let can =
            cfg!(target_os = "macos") || cx.window_backdrop_supported(rune::WindowBackdrop::Blur);
        !plain && can
    }

    pub fn set_wrap(&mut self, wrap: bool, tx: &mut Tx) {
        self.prefs.wrap = wrap;
        self.wraps.clear();
        self.save_prefs();
        tx.instant();
    }

    pub fn set_spelling(&mut self, marked: bool, tx: &mut Tx) {
        self.prefs.spelling = marked;
        self.save_prefs();
        tx.instant();
    }

    pub fn set_apart(&mut self, apart: bool, tx: &mut Tx) {
        self.prefs.apart = apart;
        self.form.apart = apart;
        self.save_prefs();
        tx.instant();
    }

    /// Whether the new session gets a worktree. Without a repository there is none to have.
    pub fn is_apart(&self) -> bool {
        self.form.apart && self.form.resume.is_none() && self.has_repository()
    }

    /// Whether the folder of the form is in a Git repository.
    pub fn has_repository(&self) -> bool {
        self.form_folder()
            .is_some_and(|own| words::repository(&own).is_some())
    }

    /// The person wants a profile for this model.
    pub fn add(&mut self, wanted: Add, tx: &mut Tx) {
        // A second click writes no second one.
        if self.adding.is_some() {
            return;
        }
        self.not_added = None;
        match self.question(Up::Add(wanted.clone())) {
            Ok(()) => self.adding = Some(wanted),
            Err(why) => self.not_added = Some(why),
        }
        tx.instant();
    }

    pub fn hear_added(&mut self, added: Added) {
        self.adding = None;
        match added {
            Added::Profile { name, notes } => {
                self.arrives = self.dialog.is_none();
                self.writes = None;
                self.key = errand::no_key();
                // One that wants a key is asked for it next.
                self.key_for = Some(name.clone());
                self.form.confirmed = None;
                self.form.profile = Some(name.clone());
                self.recall_pick();
                self.standings.remove(&name);
                self.models.remove(&name);
                self.added = Some((name, notes));
                // The list that is there does not have it.
                self.known = Known::Asked;
                self.look();
            }
            Added::Refused { why } => self.not_added = Some(why),
        }
    }

    fn hear_desk(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Some(word) = self.desk.as_ref().and_then(Engine::next) {
            changed = true;
            match word {
                Word::Says(Down::Home(home)) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.settle_form(&home);
                    let none = home.profiles.is_empty();
                    self.known = Known::Is(home);
                    self.check_chosen();
                    if self.dialog == Some(Dialog::Settings) {
                        self.check_all(false);
                    }
                    if none && self.servers.is_none() {
                        self.search();
                    }
                }
                Word::Says(Down::Found(servers)) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.servers = Some(Known::Is(servers));
                }
                Word::Says(Down::Models { profile, models }) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.models.insert(profile, Known::Is(models));
                }
                Word::Says(Down::Trees(own)) => {
                    self.questions = self.questions.saturating_sub(1);
                    // A second one comes where the page was closed and opened meanwhile.
                    if matches!(self.tidies.trees, Some(Known::Asked)) {
                        self.tidies.trees = Some(Known::Is(own));
                        // It is longer than what stood there, and its buttons are at its end.
                        tx.scroll_into_view("trees-cancel");
                    }
                }
                Word::Says(Down::Cleared {
                    gone,
                    freed,
                    stayed,
                }) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.hear_cleared(gone, freed, &stayed, tx);
                }
                Word::Says(Down::Sized { profile, why }) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.hear_sized(profile, why, tx);
                }
                Word::Says(Down::Tidied { id, why }) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.hear_tidied(&id, why, tx);
                }
                Word::Says(Down::Archived { sessions, more }) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.hear_archived(sessions, more);
                }
                Word::Says(Down::Added(added)) => {
                    self.questions = self.questions.saturating_sub(1);
                    self.hear_added(added);
                }
                Word::Says(Down::Standing { profile, standing }) => {
                    self.questions = self.questions.saturating_sub(1);
                    // It may be another account than the one that was confirmed.
                    if self.form.profile.as_ref() == Some(&profile) {
                        self.form.confirmed = None;
                    }
                    self.standings.insert(profile, Known::Is(standing));
                }
                Word::Says(Down::Over { error, .. }) => self.desk_failed(error),
                Word::Says(own) => {
                    let answers = self.hear_past(own);
                    self.questions -= usize::from(answers).min(self.questions);
                }
                Word::Gone(why) => {
                    self.desk_failed(why);
                    self.desk = None;
                }
            }
        }
        // It costs memory, and the next question starts another in a moment.
        if self.questions == 0
            && let Some(desk) = self.desk.take()
        {
            desk.leave();
        }
        changed
    }

    /// What was asked and has no answer never gets one.
    fn desk_failed(&mut self, why: Option<String>) {
        if self.questions == 0 {
            return;
        }
        self.questions = 0;
        let why = why.unwrap_or_else(|| "The engine stopped without an answer".into());
        if matches!(self.known, Known::Asked) {
            self.known = Known::Failed(why.clone());
        }
        if matches!(self.servers, Some(Known::Asked)) {
            self.servers = Some(Known::Failed(why.clone()));
        }
        self.past_failed(&why);
        if self.adding.take().is_some() {
            self.not_added = Some(why.clone());
        }
        self.tidies_failed(&why);
        for own in self.models.values_mut() {
            if matches!(own, Known::Asked) {
                *own = Known::Failed(why.clone());
            }
        }
        for own in self.standings.values_mut() {
            if matches!(own, Known::Asked) {
                *own = Known::Failed(why.clone());
            }
        }
    }

    // ---- what to open ----------------------------------------------------------------------

    pub fn profiles(&self) -> &[Profile] {
        match &self.known {
            Known::Is(home) => &home.profiles,
            _ => &[],
        }
    }

    pub fn chosen(&self) -> Option<&Profile> {
        let name = self.form.profile.as_ref()?;
        self.profiles().iter().find(|own| own.name == *name)
    }

    /// A profile that is not there any more cannot be the chosen one.
    fn settle_form(&mut self, home: &Home) {
        // A session that goes on needs the one it was made with, and no other.
        if self.form.resume.is_some() {
            return;
        }
        let there = |name: &String| home.profiles.iter().any(|own| own.name == *name);
        if !self.form.profile.as_ref().is_some_and(there) {
            let first = home.profiles.iter().find(|own| own.fault.is_none());
            self.form.profile = first.map(|own| own.name.clone());
        }
        self.recall_pick();
    }

    pub fn choose(&mut self, profile: &str) {
        if self.form.profile.as_deref() != Some(profile) {
            self.form.profile = Some(profile.into());
            // It was said of another account.
            self.form.confirmed = None;
            self.recall_pick();
        }
        self.check_chosen();
    }

    fn check_chosen(&mut self) {
        let chosen = self.chosen().filter(|own| own.fault.is_none());
        if let Some(name) = chosen.map(|own| own.name.clone()) {
            if !self.standings.contains_key(&name) {
                self.check(&name);
            }
            if self.form.resume.is_none() {
                self.ask_models(&name);
            }
        }
    }

    /// What the form opens, or the first thing that is in the way.
    pub fn wanted(&self) -> Result<Open, &'static str> {
        let profile = self.chosen().ok_or(match self.form.resume {
            Some(_) => "This session's profile no longer exists",
            None => "Choose a model",
        })?;
        if profile.fault.is_some() {
            return Err("This profile's file has an error");
        }
        let folder = match &self.form.resume {
            Some(saved) => saved.folder.clone(),
            None => words::typed(&self.form.folder.text, self.home_folder.as_deref())
                .ok_or("Enter a folder path that starts with / or ~")?,
        };
        if !folder.is_dir() {
            return Err("This folder doesn't exist");
        }
        let mut open = Open {
            profile: profile.name.clone(),
            folder,
            resume: self.form.resume.as_ref().map(|own| own.id.clone()),
            model: self
                .form
                .model
                .clone()
                .filter(|_| self.form.resume.is_none()),
            worktree: self.is_apart().then(|| {
                let words = self.edit.text.trim().lines().next();
                words.unwrap_or_default().to_owned()
            }),
            ..Open::default()
        };
        // It is another session, which begins with a part of the one that it was chosen in.
        if let Some(fork) = &self.form.fork {
            (open.resume, open.fork) = (None, Some(fork.clone()));
        }
        self.confirmed(profile, &mut open)?;
        Ok(open)
    }

    /// Puts into `open` what the person confirmed of the account of `profile`, or says what is missing.
    fn confirmed(&self, profile: &Profile, open: &mut Open) -> Result<(), &'static str> {
        let standing = self.standings.get(&profile.name);
        match (profile.confirms, standing) {
            (
                Confirms::Nothing,
                Some(Known::Is(Standing::None {
                    missing: Some(_), ..
                })),
            ) => {
                return Err("Add the API key first");
            }
            (Confirms::Nothing, _) => {}
            (_, None | Some(Known::Asked)) => return Err("Checking the account"),
            (confirms, Some(Known::Is(Standing::Ready { .. }))) => {
                let account = self.account(profile);
                if self.form.confirmed.is_none() || self.form.confirmed != account {
                    return Err("Tick the box above first");
                }
                match (confirms, account) {
                    (Confirms::ChatgptAccount, Some((_, label))) => {
                        open.chatgpt_account = Some(label.ok_or("No account is signed in")?);
                    }
                    _ => open.team_credits_disabled = true,
                }
            }
            (_, Some(_)) => return Err("The account isn't ready"),
        }
        Ok(())
    }

    /// The account of `profile` that a confirmation would be about, once it is known to fit.
    pub fn account(&self, profile: &Profile) -> Option<(String, Option<String>)> {
        match self.standings.get(&profile.name) {
            Some(Known::Is(Standing::Ready { labels })) => {
                Some((profile.name.clone(), labels.first().cloned()))
            }
            _ => None,
        }
    }

    /// The person ticks the box, or takes that back.
    pub fn toggle_confirmed(&mut self) {
        let account = self.chosen().and_then(|own| self.account(own));
        self.form.confirmed = match self.form.confirmed == account {
            true => None,
            false => account,
        };
    }

    /// Opens what the form says.
    pub fn open_form(&mut self, tx: &mut Tx) {
        if let Ok(open) = self.wanted() {
            // It counts for this session alone.
            self.form.confirmed = None;
            // What is in the message box is what the session begins with.
            let begun = !self.pasted.whole(&self.edit.text).is_empty();
            self.begins = self.form.resume.is_none() && begun;
            let effort = self.form.effort.as_ref().and_then(|_| self.chosen_effort());
            self.first_effort = effort.filter(|_| self.form.resume.is_none());
            self.turn_to(Next::Open(open), tx);
        } else if let Err(why) = self.wanted() {
            // The page says it too, but not to whoever only hears it.
            tx.announce(why.to_owned(), LiveRegion::Polite);
        }
    }

    /// Goes on with a saved session: at once where nothing has to be confirmed for it.
    pub fn resume(&mut self, saved: Listed, tx: &mut Tx) {
        // It is here already, and goes on.
        if self.is_aside(&saved.id) {
            return self.bring(&saved.id, tx);
        }
        let Some(profile) = saved.profile.clone() else {
            return;
        };
        self.form.confirmed = None;
        self.form.fork = None;
        self.keep_first();
        self.form.resume = Some(saved);
        self.choose(&profile);
        let plain = self.chosen().map(|own| own.confirms) == Some(Confirms::Nothing);
        match self.wanted() {
            Ok(open) if plain => self.turn_to(Next::Open(open), tx),
            _ => self.turn_to(Next::Home, tx),
        }
    }

    /// Opens the session that ended here once more.
    pub fn again(&mut self, tx: &mut Tx) {
        let Some(open) = self.opened.clone() else {
            return self.go(Next::Home, tx);
        };
        let id = match &self.talk {
            Some(talk) => Some(talk.session.thread_id.clone()),
            None => open.resume,
        };
        let Some(id) = id else {
            return self.go(Next::Home, tx);
        };
        let saved = Listed {
            id,
            asked: self
                .name
                .clone()
                .or(self.talk.as_ref().map(title))
                .unwrap_or_default(),
            profile: Some(open.profile),
            // One with a worktree of its own goes on there.
            folder: match &self.talk {
                Some(talk) => talk.session.cwd.clone(),
                None => open.folder,
            },
            ..Listed::default()
        };
        self.resume(saved, tx);
    }

    pub fn fresh(&mut self, tx: &mut Tx) {
        self.form.resume = None;
        self.form.fork = None;
        self.form.confirmed = None;
        self.filter.focused = false;
        // The list would lie over the form.
        self.close_list();
        self.turn_to(Next::Home, tx);
    }

    /// Whether something runs that the end of the session in front would stop.
    pub fn works(&self) -> bool {
        let talk = self.talk.as_ref();
        self.stage == Stage::Live && !self.leaving && talk.is_some_and(aside::works)
    }

    /// Leaves what is open for what is `next`, once the person knows what that stops.
    pub fn go(&mut self, next: Next, tx: &mut Tx) {
        if self.stops(&next) {
            self.ask_to_leave(next, tx);
        } else {
            self.leave(next, tx);
        }
        tx.instant();
    }

    /// Whether `next` ends something that runs. The window takes every session along.
    pub fn stops(&self, next: &Next) -> bool {
        match next {
            Next::Quit => self.at_work() > 0,
            _ => self.works(),
        }
    }

    fn ask_to_leave(&mut self, next: Next, tx: &mut Tx) {
        self.dialog = Some(Dialog::Leave(next));
        // It shows what Enter presses.
        tx.focus_when_shown("leave-stay", true);
    }

    pub fn leave(&mut self, next: Next, tx: &mut Tx) {
        self.dialog = None;
        if self.engine.is_some() {
            // The next one can be the same session, which is free only once this one is saved.
            self.leaving = true;
            self.send(Request::Quit);
            // One that hangs reads no request. It is ended for that, but not before its time.
            if let Some(engine) = &mut self.engine {
                engine.finish();
            }
            if self.stage == Stage::Opening
                && let Some(engine) = self.engine.take()
            {
                engine.leave();
                self.leaving = false;
                self.begins = false;
                self.stage = Stage::Home;
                return self.next(next, tx);
            }
            self.after = Some(next);
            return;
        }
        self.next(next, tx);
    }

    fn next(&mut self, next: Next, tx: &mut Tx) {
        match next {
            Next::Home => {
                self.close();
                // Whoever comes back to it may have signed in or out elsewhere.
                self.standings.clear();
                self.look();
                self.arrives = true;
            }
            Next::Open(open) => {
                // The button that did it goes, and the one beside it is not meant by the next key.
                self.form.folder.focused = false;
                tx.blur();
                self.open(open);
            }
            Next::Bring(id) => {
                self.close();
                self.bring(&id, tx);
                self.look();
            }
            Next::Quit => tx.quit(),
        }
        tx.instant();
    }

    /// What the draft of the session that is open is kept by. A session in which nothing was said
    /// is not saved, so what was written there waits for the next one in the same folder.
    fn draft_name(&self) -> Option<String> {
        let talk = self.talk.as_ref()?;
        Some(match is_unsaved(talk) {
            true => format!("new in {}", talk.session.cwd.display()),
            false => talk.session.thread_id.clone(),
        })
    }

    /// Keeps what was written for a new session, where another one is opened in its place. The next
    /// new session in the same folder has it, in this window alone: what the profile lets Skel keep
    /// is not known yet.
    fn keep_first(&mut self) {
        if self.talk.is_some() {
            return;
        }
        self.unfold_pasted();
        if self.edit.text.trim().is_empty() {
            return;
        }
        let folder = words::typed(&self.form.folder.text, self.home_folder.as_deref());
        if let Some(folder) = folder {
            let name = format!("new in {}", folder.display());
            self.drafts.keep(&name, &self.edit.text, false);
        }
        self.edit = TextEdit::new("");
    }

    /// Keeps what was written and not sent, comments too.
    fn keep_draft(&mut self) {
        let Some(name) = self.draft_name() else {
            return;
        };
        self.unfold_pasted();
        if let Some(notes) = self.take_notes() {
            self.give_back(&notes);
        }
        let keeps = self.talk.as_ref().is_some_and(|talk| talk.session.keeps);
        self.drafts.keep(&name, &self.edit.text, keeps);
    }

    /// Puts the keys into the form, once it is there: in the message box, where Enter starts the session,
    /// or on the box that a session that goes on needs ticked.
    fn arrive(&mut self, tx: &mut Tx) {
        if !self.arrives || self.covered() {
            return;
        }
        if self.stage != Stage::Home {
            self.arrives = false;
            return;
        }
        if !matches!(&self.known, Known::Is(home) if !home.profiles.is_empty()) {
            return;
        }
        // Whoever began to write elsewhere goes on there.
        if self.filter.focused {
            self.arrives = false;
            return;
        }
        let key = match self.form.resume {
            None => "prompt",
            // It comes once the account was asked about. A key that is pressed before that keeps the
            // keys where they are: none that is meant for something else may tick this box.
            Some(_) => "confirm",
        };
        self.arrives = false;
        self.edit.focused = key == "prompt";
        self.form.folder.focused = false;
        tx.focus_when_shown(key, true);
    }

    /// Nothing of the last session is shown any more.
    fn close(&mut self) {
        if self.talk.is_some() {
            self.keep_draft();
            self.edit = TextEdit::new("");
            self.pasted = Pasted::default();
        }
        self.dragged = None;
        self.tell(None);
        self.watch = Watch::default();
        self.panels.clear();
        if let Some(talk) = self.talk.take() {
            let name = talk.feed.name().to_owned();
            session_view::forget_sessions(std::slice::from_ref(&name));
        }
        self.forget_find();
        self.stage = Stage::Home;
        self.opened = None;
        self.name = None;
        self.changes = false;
        self.beside = Beside::default();
        self.changes_shown = DiffDocState::new(vec![]);
        self.last_line = None;
        self.notes = Notes::default();
        self.turns = Turns::default();
        self.branch = None;
    }

    fn open(&mut self, open: Open) {
        self.close();
        let resumed = self.form.resume.as_ref();
        let resumed = resumed.filter(|own| open.resume.as_ref() == Some(&own.id));
        let called = |own: &Listed| own.name.clone().unwrap_or_else(|| own.asked.clone());
        self.name = resumed.map(|own| skel_events::one_row(called(own).trim()));
        self.name.take_if(|own| own.is_empty());
        self.over = None;
        match self.start() {
            Ok(engine) => {
                engine.say(Up::Open(open.clone()));
                self.engine = Some(engine);
                self.stage = Stage::Opening;
                self.prefs.profile = Some(open.profile.clone());
                self.prefs.folder = Some(open.folder.clone());
                self.save_prefs();
            }
            Err(why) => self.stage = Stage::Over { why: Some(why) },
        }
        self.opened = Some(open);
    }

    // ---- the session -----------------------------------------------------------------------

    /// Asks something of the session that is open, and of no other. Whether there was somebody to ask.
    fn send(&self, request: Request) -> bool {
        let (Some(engine), Some(talk)) = (&self.engine, &self.talk) else {
            return false;
        };
        engine.say(Up::Do {
            run: talk.run.clone(),
            request,
        })
    }

    /// Asks what differs in the folder since the session began. The answer is in `Talk::compared`.
    pub fn compare(&self) {
        if let (Some(engine), Some(talk)) = (&self.engine, &self.talk) {
            let run = talk.run.clone();
            engine.say(Up::Compare { run });
        }
    }

    fn act(&mut self, acts: Vec<Act>, tx: &mut Tx) {
        for act in acts {
            match act {
                Act::Send(request) => drop(self.send(request)),
                Act::GiveBack(texts) => self.give_back(&texts.join("\n\n")),
                Act::Asked => self.asked(tx),
                Act::Fold(cards) => self.fold(&cards),
            }
        }
    }

    /// Folds these cards of the transcript. The person can open each.
    fn fold(&mut self, cards: &[FileCard]) {
        let Some(name) = self.talk.as_ref().map(|talk| talk.feed.name().to_owned()) else {
            return;
        };
        for card in cards {
            let shown = session_view::tools::session_relative(self, &name, &card.file);
            // As `session-view` names what was opened or folded of a card.
            let key = format!("tool:{}/file:{shown}", card.first);
            session_view::disclosure::set_open(self, &key, false);
        }
    }

    fn give_back(&mut self, text: &str) {
        give_back(&mut self.edit, text);
    }

    /// Another question is in front, or none any more.
    fn asked(&mut self, tx: &mut Tx) {
        let why = std::mem::replace(&mut self.why, TextEdit::new(""));
        if !why.text.trim().is_empty() {
            // The question went away under what they wrote.
            self.give_back(&why.text);
        }
        let talk = self.talk.as_ref();
        match talk.and_then(|talk| talk.cards.front()) {
            Some(card) => {
                let said = format!("Skel needs you. {}", card.ask.title);
                tx.announce(said, LiveRegion::Assertive);
                // A low window has no room for the box of a comment any more.
                let comments = self.comments() || self.notes.words.focused;
                // Nothing may lie over it: what is not seen cannot be answered.
                self.uncover(tx);
                self.filter.focused &= self.has_filter();
                // Keys go to the card only from someone who is not writing. From anywhere else they do,
                // so that none is left on an answer to the question before. A number that is
                // written into the filter or a comment is no answer either, and neither is Enter on
                // a changed line or a session.
                let writes = self.has_draft() || self.edit.is_composing();
                if comments && !self.comments() {
                    // The comment is kept. What they write on goes where it is no answer.
                    self.write(tx);
                } else if !(self.edit.focused && writes
                    || self.filter.focused
                    || self.find.is_focused()
                    || self.beside(tx))
                {
                    self.edit.focused = false;
                    tx.focus_when_shown(CARD, true);
                }
                self.watch(tx);
            }
            // Words for the filter are no message, and Enter after them must not send any.
            None if self.filter.focused && self.has_filter()
                || self.find.is_focused()
                || self.beside(tx) => {}
            None if self.goes_on_with_remark() => self.write_remark(tx),
            None => self.write(tx),
        }
    }

    /// Whether the person writes a comment, or goes through the changes or the sessions by key,
    /// beside the session.
    fn beside(&self, tx: &Tx) -> bool {
        let sides = ["side", DIVIDER, "changes-panel"];
        let there = sides.iter().any(|own| tx.focus_within(own));
        self.comments() || self.wide() && there && tx.focus_visible()
    }

    /// Waits until the question in front is on the screen. Until then nothing can be meant for it.
    fn watch(&self, tx: &mut Tx) {
        let Some(talk) = &self.talk else { return };
        let run = talk.run.clone();
        if let Some(id) = talk.front() {
            tx.after_presented(move |app: &mut App, outcome, tx| {
                // Another session can be in front by now, with a question of the same number.
                if !app.is_run(&run) {
                    return;
                }
                // Of a window that is hidden it is told anew once that is over.
                if matches!(outcome, rune::PresentedOutcome::Presented(_)) && !app.covered() {
                    app.on_screen(id, tx);
                }
            });
        }
    }

    /// Whether the session in front is of this run. Every engine counts its questions from one.
    pub fn is_run(&self, run: &Run) -> bool {
        self.talk.as_ref().is_some_and(|talk| talk.run == *run)
    }

    /// The question `id` is on the screen.
    pub fn on_screen(&mut self, id: u64, tx: &mut Tx) {
        let now = self.clock;
        let card = self.talk.as_mut().and_then(|talk| talk.cards.front_mut());
        if let Some(card) = card.filter(|card| card.ask.id == id) {
            card.drawn(now);
            wake(card, tx);
        }
    }

    /// The window was away, and what was on it then may have been seen by nobody.
    pub fn back(&mut self, tx: &mut Tx) {
        if let Some(card) = self.talk.as_mut().and_then(|talk| talk.cards.front_mut()) {
            card.unseen();
            self.watch(tx);
        }
        self.watch_bring_back(tx);
        tx.instant();
    }

    /// Puts the person's keys where they belong now: in the changes if they lie over the session, with
    /// a question, or in the message box.
    fn focus(&mut self, tx: &mut Tx) {
        match self.talk.as_ref().and_then(Talk::front) {
            _ if self.over() => self.enter_beside(tx),
            _ if self.goes_on_with_remark() => self.write_remark(tx),
            Some(_) if !self.has_draft() => {
                self.edit.focused = false;
                tx.focus_when_shown(CARD, true);
            }
            _ => self.write(tx),
        }
    }

    /// The same after a key that was pressed elsewhere. If it is pressed twice, the second one is no
    /// answer to a question.
    pub fn give_back_keys(&mut self, tx: &mut Tx) {
        let now = self.clock;
        if let Some(card) = self.talk.as_mut().and_then(|talk| talk.cards.front_mut()) {
            card.disturbed(now);
            wake(card, tx);
        }
        // Else what is written on goes to the message, or answers the question.
        match self.goes_on_with_note() {
            true => self.write_note(tx),
            false => self.focus(tx),
        }
    }

    // ---- the panels ------------------------------------------------------------------------

    /// Runs the panels that are on the screen, each when there is something new for it to see.
    fn run_panels(&mut self, tx: &mut Tx) -> bool {
        let Some(wake) = self.wake.clone().filter(|_| !self.panels.is_empty()) else {
            return false;
        };
        let shown = self.stage == Stage::Live && self.side_open();
        let host = (&self.panel_program, &wake);
        let mut changed = false;
        for own in &mut self.panels {
            if own.poll(self.clock, shown, host, tx) {
                changed = true;
                if let State::Out(why) = &own.state {
                    let said = format!("The panel {} was switched off: {why}", own.name);
                    tx.announce(said, LiveRegion::Polite);
                }
            }
        }
        changed
    }

    /// The person switches the panel `name` off, or on again. That is kept for the next session.
    pub fn switch_panel(&mut self, name: &str, tx: &mut Tx) {
        let Some(own) = self.panels.iter_mut().find(|own| own.name == name) else {
            return;
        };
        own.switch();
        self.prefs.panels_off.retain(|off| off != name);
        if own.state == State::Off {
            self.prefs.panels_off.push(name.into());
        }
        self.save_prefs();
        tx.instant();
    }

    /// Whether the session is being left, which takes until it is saved.
    pub fn is_leaving(&self) -> bool {
        self.leaving
    }

    /// Puts the person's keys in the message box, which nothing covers then.
    pub fn go_write(&mut self, tx: &mut Tx) {
        self.uncover(tx);
        self.filter.focused = false;
        self.write(tx);
        tx.instant();
    }

    /// Puts the person's keys in the message box.
    pub fn write(&mut self, tx: &mut Tx) {
        self.notes.words.focused = false;
        self.edit.focused = true;
        tx.focus_when_shown("prompt", false);
    }

    fn hear_engine(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        let mut patched = false;
        let mut compared = None;
        // As many as a frame has time for.
        for _ in 0..500 {
            let Some(word) = self.engine.as_ref().and_then(Engine::next) else {
                break;
            };
            changed = true;
            match word {
                Word::Says(Down::Opened { run, session }) => {
                    self.count += 1;
                    self.order = self.count;
                    self.branch = words::branch(&session.cwd);
                    self.watch = Watch::new(session.alerts);
                    // Without any, those of this window stay.
                    if !session.recalled.is_empty() {
                        self.history = PromptHistory::default();
                        for text in &session.recalled {
                            let entry = Entry::of(&TextEdit::new(text));
                            self.history.add(entry, false);
                        }
                    }
                    self.talk = Some(Talk::new(run, *session, self.now_ms));
                    self.stage = Stage::Live;
                    if self.edit.text.is_empty()
                        && let Some(name) = self.draft_name()
                        && let Some(draft) = self.drafts.of(&name)
                    {
                        self.edit = TextEdit::new(&draft);
                        // It was for one new session, and the next one in this folder has it no more.
                        if self.talk.as_ref().is_some_and(is_unsaved) {
                            self.drafts.keep(&name, "", false);
                        }
                    }
                    self.write(tx);
                    // It counts from the next turn on, so it comes before the first message.
                    let effort = self.first_effort.take();
                    if let (Some(effort), Some(talk)) = (effort, &self.talk)
                        && talk.session.effort.as_ref() != Some(&effort)
                        && talk.session.efforts.iter().any(|(own, _)| *own == effort)
                    {
                        self.send(Request::Effort(effort));
                    }
                    if std::mem::take(&mut self.begins) {
                        self.say(tx);
                    }
                    self.begin_fork(tx);
                    self.begin_changes();
                    self.begin_bookmarks();
                    // The one before it is free by now.
                    self.look();
                }
                Word::Says(Down::Event(event)) => {
                    let ended = matches!(event, skel_events::Event::TurnEnded { .. });
                    let heard = matches!(event, skel_events::Event::Heard(_));
                    // It may have made a file, or taken one away.
                    if ended || matches!(event, skel_events::Event::Finished { .. }) {
                        self.files.changed();
                    }
                    let step = matches!(&event, skel_events::Event::Finished { finish, .. }
                        if review::may_change(finish));
                    self.beside.heard(&event);
                    let now = self.now_ms;
                    if let Some(talk) = &mut self.talk {
                        let before = talk.changes.len();
                        let acts = talk.happened(event, now);
                        patched |= talk.changes.len() != before;
                        self.act(acts, tx);
                    }
                    // It is saved from the first message on, and its turns say when it was used.
                    if ended || heard && !self.is_listed() {
                        self.look();
                    }
                    if ended {
                        self.branch = self
                            .talk
                            .as_ref()
                            .and_then(|talk| words::branch(&talk.session.cwd));
                    }
                    if ended || step && self.shows_changes() {
                        self.ask_changes();
                    }
                }
                Word::Says(Down::Panel(own)) => {
                    let on = !self.prefs.panels_off.contains(&own.name);
                    self.panels.push(Panel::new(own, on));
                }
                Word::Says(Down::Sees { panel, value }) => {
                    let own = self.panels.iter_mut().find(|own| own.name == panel);
                    own.into_iter().for_each(|own| own.sees(value.clone()));
                }
                Word::Says(Down::Revoked { panel }) => {
                    self.panels.retain(|own| own.name != panel);
                }
                Word::Says(Down::Standing { profile, standing }) => {
                    self.standings.insert(profile, Known::Is(standing));
                }
                Word::Says(Down::Over { code, error }) => self.over = Some((code, error)),
                Word::Says(
                    Down::Hello(_)
                    | Down::Home(_)
                    | Down::Found(_)
                    | Down::Added(_)
                    | Down::Refused { .. }
                    | Down::Left { .. }
                    | Down::Tidied { .. }
                    | Down::Sized { .. }
                    | Down::Trees(_)
                    | Down::Cleared { .. }
                    | Down::Archived { .. }
                    | Down::Models { .. },
                ) => {}
                Word::Says(Down::Compared(own)) => {
                    compared = self.talk.as_mut().map(|talk| talk.compares(own));
                }
                Word::Says(Down::Brought(own)) => self.hear_brought(own, tx),
                Word::Says(Down::Undone { why }) => self.hear_undone(why, tx),
                Word::Says(Down::Committed(own)) => self.hear_committed(own, tx),
                Word::Says(Down::Points(own)) => self.hear_points(own, tx),
                Word::Says(Down::Back(own)) => self.hear_back(own, tx),
                Word::Says(Down::Restored { why }) => self.hear_restored(why, tx),
                // It was asked at the desk.
                Word::Says(Down::Saying(_) | Down::Spending(_) | Down::Exported { .. }) => {}
                Word::Gone(why) => self.gone(why, tx),
            }
        }
        if let Some(talk) = &mut self.talk {
            talk.feed.settle();
        }
        // Once a frame, however many came: it costs all the files.
        match compared {
            Some(again) => self.hear_compared(again, tx),
            None if patched => self.redraw_changes(tx),
            None => {}
        }
        changed
    }

    /// Whether the list has the session that is open.
    pub fn is_listed(&self) -> bool {
        let (Some(talk), Known::Is(home)) = (&self.talk, &self.known) else {
            return false;
        };
        let id = &talk.session.thread_id;
        home.sessions.iter().any(|own| own.id == *id)
    }

    /// The engine is there no more. Nothing it asked can be answered.
    fn gone(&mut self, why: Option<String>, tx: &mut Tx) {
        if let Some(engine) = self.engine.take() {
            engine.leave();
        }
        self.panels.clear();
        if self.pasted.lose_pictures() {
            let why = "Pictures that you hadn't sent were deleted with the session.";
            self.pasted.refused = Some(why.into());
        }
        let now = self.now_ms;
        let acts = self.talk.as_mut().map(|talk| talk.lost(now));
        self.act(acts.unwrap_or_default(), tx);
        let why = ended_by(self.over.take(), why);
        let left = std::mem::take(&mut self.leaving);
        self.dialog = None;
        // The person meant to leave, and has.
        if let Some(next) = self.after.take() {
            return self.next(next, tx);
        }
        // What was to be said first is still in the message box, and is the person's to send.
        self.begins = false;
        self.stage = Stage::Over {
            why: why.filter(|_| !left),
        };
        self.redraw_changes(tx);
        self.look();
    }

    /// An answer to the question in front, by its number: a click can come from one before it.
    pub fn answer(&mut self, id: u64, at: usize, tx: &mut Tx) {
        if self.covered() {
            return;
        }
        let now = self.clock;
        let card = self.talk.as_mut().and_then(|talk| talk.cards.front_mut());
        if let Some(card) = card.filter(|card| card.ask.id == id) {
            let took = card.choose(at, now);
            wake(card, tx);
            self.took(took, tx);
        }
    }

    /// No, and what the person wrote.
    pub fn refuse(&mut self, tx: &mut Tx) {
        let card = self.talk.as_ref().and_then(|talk| talk.cards.front());
        if let Some(card) = card {
            let requests = card.refuse(&self.why.text);
            let why = std::mem::replace(&mut self.why, TextEdit::new(""));
            // It is there still if the no could not be sent.
            if !self.took(Took::Answers(requests), tx) {
                self.why = why;
            }
        }
    }

    /// Does what came of the question. Whether an answer went out.
    fn took(&mut self, took: Took, tx: &mut Tx) -> bool {
        match took {
            Took::Nothing => {}
            Took::Moved => tx.instant(),
            Took::Asks => {
                self.why.focused = true;
                tx.focus_when_shown(WHY, false);
                tx.instant();
            }
            Took::Answers(requests) => {
                let mut sent = true;
                let stops = requests.iter().any(|own| matches!(own, Request::Stop(_)));
                for request in requests {
                    sent = sent && self.send(request);
                }
                tx.instant();
                if !sent {
                    // The question stays, and nobody is told that it was answered.
                    if let Some(card) = self.talk.as_mut().and_then(|own| own.cards.front_mut()) {
                        card.unsent = true;
                    }
                    let why = "Couldn't send your answer";
                    tx.announce(why.to_owned(), LiveRegion::Assertive);
                    return false;
                }
                let now = self.now_ms;
                let acts = self.talk.as_mut().map(|talk| talk.answered(stops, now));
                self.asked(tx);
                self.act(acts.unwrap_or_default(), tx);
                return true;
            }
        }
        false
    }

    /// A key while a question is in front and nobody writes. Whether it was for the question.
    fn card_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.covered() {
            return false;
        }
        let now = self.clock;
        let says_no = self.escape_says_no();
        let drafted = self.has_draft();
        let Some(talk) = &mut self.talk else {
            return false;
        };
        let run = talk.run.clone();
        let Some(card) = talk.cards.front_mut() else {
            return false;
        };
        // A page at a time, so that all of it passes before their eyes.
        let page = match ev.key {
            Key::PageDown => 1,
            Key::PageUp => -1,
            _ => 0,
        };
        if page != 0 {
            tx.scroll_page(request_key(&run, card.ask.id), page);
            return true;
        }
        let bare = !(ev.mods.ctrl || ev.mods.alt || ev.mods.cmd || ev.mods.logo);
        // What Enter and a digit are meant for is sure only while the card has the keys, and while
        // no draft waits, unless the person moved the mark.
        let own = tx.focused() == Some(CARD);
        let waits = drafted && !card.moved;
        let key = match &ev.key {
            _ if !bare => return false,
            Key::Up => card::Key::Up,
            Key::Down => card::Key::Down,
            Key::Escape if !own && !says_no => return false,
            Key::Escape => card::Key::Escape,
            // That of a button is the button's. One with shift is a new line, and no answer.
            Key::Enter if ev.mods.shift || !own && tx.focused().is_some() => return false,
            Key::Enter if own && !waits => card::Key::Enter,
            Key::Enter => {
                self.focus(tx);
                return true;
            }
            Key::Text(text) => match text.parse::<usize>() {
                Ok(digit) if text.len() == 1 && own && !waits => card::Key::Digit(digit),
                // A letter is for what they write, and is not lost.
                _ => {
                    let _ = card.key(card::Key::Other, now);
                    let saying = card.saying;
                    let field = match saying {
                        true => &mut self.why,
                        false => &mut self.edit,
                    };
                    field.insert_user(text);
                    match saying {
                        true => {
                            self.why.focused = true;
                            tx.focus_when_shown(WHY, false);
                        }
                        false => self.write(tx),
                    }
                    tx.instant();
                    return true;
                }
            },
            _ => return false,
        };
        // Whatever had the keys, they are the card's from here on.
        if !own {
            tx.focus(CARD, true);
        }
        // An arrow was for what had them. So it only brings them here, and no Enter right after it
        // is an answer.
        if !own && matches!(key, card::Key::Up | card::Key::Down) {
            card.disturbed(now);
            wake(card, tx);
            tx.instant();
            return true;
        }
        if tx.key_repeat() && !matches!(key, card::Key::Up | card::Key::Down) {
            return true;
        }
        let took = card.key(key, now);
        wake(card, tx);
        self.took(took, tx);
        true
    }

    pub fn say(&mut self, tx: &mut Tx) {
        self.say_so(self.prefs.cuts, tx);
    }

    /// Sends the message. While an answer is written it waits for that, unless it `cuts`.
    fn say_so(&mut self, cuts: bool, tx: &mut Tx) {
        let written = self.edit.text.trim().to_owned();
        let text = self.pasted.whole(&written);
        if text.is_empty() || self.stage != Stage::Live || self.leaving || self.shows_keys() {
            return;
        }
        if let Some(command) = words::command(&written) {
            let command = command.to_owned();
            return self.command(&command, &written, tx);
        }
        self.no_command = None;
        self.too_long = is_too_long(&text);
        if self.too_long {
            tx.instant();
            return;
        }
        let entry = match self.pasted.is_empty() {
            true => Entry::of(&self.edit),
            // A picture is gone with its session, and what is kept is for all of them.
            false => Entry::of(&TextEdit::new(self.pasted.words(&written))),
        };
        self.history.add(entry, false);
        self.pasted = Pasted::default();
        let focused = self.edit.focused;
        self.edit = TextEdit::new("");
        self.edit.focused = focused;
        self.said(text, cuts, tx);
    }

    /// Sends the comments on the changes and on answers, as one message.
    pub fn send_notes(&mut self, tx: &mut Tx) {
        if self.stage != Stage::Live || self.leaving {
            return;
        }
        let Some(text) = self.take_notes() else {
            return;
        };
        if is_too_long(&text) {
            // The person can shorten it there.
            self.give_back(&text);
            self.too_long = true;
            tx.instant();
            return;
        }
        self.history.add(Entry::of(&TextEdit::new(&text)), false);
        self.said(text, self.prefs.cuts, tx);
        // The button that did it is gone.
        self.give_back_keys(tx);
    }

    /// Whether the keys are listed over the message box: while `?` is all there is in it, as in the
    /// terminal. It is typed as any other character, so a message can begin with it.
    pub fn shows_keys(&self) -> bool {
        self.edit.text == "?"
            && !self.keys_closed
            && self.talk.as_ref().is_some_and(|own| own.front().is_none())
    }

    /// Reads on in the list of keys, which a low window cuts off.
    fn page_keys(&self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let page = match ev.key {
            Key::PageDown => 1,
            Key::PageUp => -1,
            _ => return false,
        };
        let shown = self.shows_keys() || self.dialog == Some(Dialog::Keys);
        if shown {
            tx.scroll_page(KEYS, page);
        }
        shown
    }

    pub fn ask_keys(&mut self, tx: &mut Tx) {
        self.dialog = Some(Dialog::Keys);
        tx.instant();
    }

    /// Shows every step and thought, or folds them.
    pub fn unfold(&mut self, tx: &mut Tx) {
        self.unfolded = !self.unfolded;
        let said = if self.unfolded {
            "Steps shown"
        } else {
            "Steps folded"
        };
        self.mention(said, tx);
        tx.instant();
    }

    /// The answer as the model wrote it.
    pub fn copy_answer(&mut self, tx: &mut Tx) {
        if let Some(answer) = self.talk.as_ref().and_then(|talk| talk.answer.clone()) {
            tx.copy(answer);
            self.mention("Copied the last answer", tx);
        }
    }

    fn said(&mut self, text: String, cuts: bool, tx: &mut Tx) {
        let acts = self.talk.as_mut().map(|talk| {
            talk.news = News::default();
            talk.say(text, cuts)
        });
        self.act(acts.unwrap_or_default(), tx);
        let name = self.talk.as_ref().map(|talk| talk.feed.name().to_owned());
        self.turns = Turns::default();
        if let Some(name) = name {
            tx.scroll_to_bottom(format!("scroll-{name}"));
        }
        tx.instant();
    }

    pub fn interrupt(&mut self, tx: &mut Tx) {
        if self.talk.as_ref().is_some_and(Talk::running) {
            self.send(Request::Interrupt);
            tx.instant();
        }
    }

    pub fn compact(&mut self, tx: &mut Tx) {
        let acts = self.talk.as_mut().map(Talk::compact);
        self.act(acts.unwrap_or_default(), tx);
    }

    pub fn set_effort(&mut self, effort: &str) {
        self.send(Request::Effort(effort.into()));
    }

    /// Turns read-only on or off for the turns after this. The engine says no while a turn runs,
    /// which keeps the permissions it began with.
    pub fn read_only(&mut self, tx: &mut Tx) {
        let Some(talk) = &mut self.talk else { return };
        let request = talk.read_only();
        if !self.send(request)
            && let Some(talk) = &mut self.talk
        {
            talk.read_only_unsent();
        }
        tx.instant();
    }

    /// Has a message that waits back in the message box.
    pub fn edit_held(&mut self, at: usize, text: &str, tx: &mut Tx) {
        let talk = self.talk.as_mut();
        if talk.is_some_and(|talk| talk.take_held(at, text)) {
            self.give_back(text);
            self.write(tx);
        }
    }

    pub fn drop_held(&mut self, at: usize, text: &str, tx: &mut Tx) {
        let talk = self.talk.as_mut();
        if talk.is_some_and(|talk| talk.take_held(at, text)) {
            // Words on the screen would lie over the others that wait.
            tx.announce("Removed".to_owned(), LiveRegion::Polite);
            self.give_back_keys(tx);
            tx.instant();
        }
    }

    /// Sends a message that waits, though that cuts the answer off.
    pub fn send_held(&mut self, at: usize, text: &str, tx: &mut Tx) {
        let acts = self.talk.as_mut().map(|talk| talk.send_held(at, text));
        self.act(acts.unwrap_or_default(), tx);
        self.give_back_keys(tx);
        tx.instant();
    }

    /// Moves a message that waits up or down among the others, by key.
    pub fn move_held(&mut self, at: usize, text: &str, down: bool, tx: &mut Tx) {
        let to = if down {
            Some(at + 1)
        } else {
            at.checked_sub(1)
        };
        let talk = self.talk.as_mut();
        if let (Some(to), Some(talk)) = (to, talk)
            && talk.move_held(at, to, text)
        {
            tx.focus_when_shown(held_key(to), true);
            let said = format!("Moved to {} of {}", to + 1, talk.held.len());
            tx.announce(said, LiveRegion::Polite);
        }
        tx.instant();
    }

    /// The same by pointer: it goes along with it, a row at a time.
    pub fn drag_held(&mut self, at: usize, drag: &mut Drag, tx: &mut Tx) {
        let Some(talk) = &mut self.talk else { return };
        match drag.phase {
            Phase::Down => {
                self.dragged = talk.held.get(at).map(|text| (at, text.clone()));
            }
            Phase::Move => {
                if let Some((now, text)) = &mut self.dragged {
                    let last = talk.held.len().saturating_sub(1);
                    let to = at as f32 + (drag.dy / HELD).round();
                    let to = (to.max(0.0) as usize).min(last);
                    if talk.move_held(*now, to, text) {
                        *now = to;
                    }
                }
            }
            Phase::Up => self.dragged = None,
        }
        tx.instant();
    }

    /// Ends a command in the background.
    pub fn stop(&mut self, id: &str) {
        self.send(Request::Stop(id.into()));
        if let Some(talk) = &mut self.talk {
            talk.stopping.push(id.into());
        }
    }

    /// Shows the changes, also where another tab is in front of them, or takes the right side away.
    pub fn toggle_changes(&mut self, tx: &mut Tx) {
        match self.shows_changes() {
            true => self.close_beside(tx),
            false => self.choose_tab(None, tx),
        }
    }

    /// Puts the keys on the lines of the changes, one of which is marked.
    pub fn enter_changes(&mut self, tx: &mut Tx) {
        self.edit.focused = false;
        self.filter.focused = false;
        let key = match changes::mark(&mut self.changes_shown.state, self.last_line) {
            true => LINES,
            false => self.no_lines(),
        };
        tx.focus_when_shown(key, true);
    }

    /// The keys come to the lines of the changes, or go. A line is marked only while they are there.
    pub fn lines_have(&mut self, has: bool, tx: &mut Tx) {
        self.lines_have_keys = has;
        let shown = &mut self.changes_shown.state;
        match has {
            true => drop(changes::mark(shown, self.last_line)),
            false => {
                self.last_line = shown.cursor();
                shown.set_cursor(None);
            }
        }
        tx.instant();
    }

    /// A key on the lines of the changes, or on a button of a comment there.
    pub fn changes_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        match self.changes_shown.state.handle_key(ev, tx) {
            DiffAction::Handled => {}
            DiffAction::Select(range) => self.mark_lines(range, tx),
            DiffAction::Comment(range) => self.comment(range, tx),
            // It is the no of a question that waits, and closes what lies over the session.
            _ if ev.key == Key::Escape && !self.over() && !self.escape_says_no() => self.focus(tx),
            _ if !(ev.mods.ctrl || ev.mods.cmd || ev.mods.alt)
                && matches!(&ev.key, Key::Text(own) if own == "v") =>
            {
                self.see_here(tx);
            }
            // There is no file or part of one further on. It is no letter of a message for that.
            // With Ctrl or Command it is a key of the window.
            _ if !(ev.mods.ctrl || ev.mods.cmd || ev.mods.alt)
                && matches!(&ev.key, Key::Text(own) if "[]jk".contains(own.as_str())) => {}
            _ => return false,
        }
        tx.instant();
        true
    }

    /// Whether Escape is the no of a question from wherever the keys are. While a turn runs beside a
    /// question about an extension it is that only from its card: elsewhere it stops the turn.
    pub fn escape_says_no(&self) -> bool {
        let talk = self.talk.as_ref();
        talk.is_some_and(|talk| talk.front().is_some() && (talk.held_up() || !talk.running()))
    }

    pub fn set_look(&mut self, look: Look, tx: &mut Tx) {
        self.prefs.look = look;
        self.save_prefs();
        tx.set_color_scheme(match look {
            Look::System => ColorScheme::System,
            Look::Light => ColorScheme::Light,
            Look::Dark => ColorScheme::Dark,
        });
        tx.instant();
    }

    /// Draws the window a step larger or smaller, or at its normal size, and remembers that.
    pub fn zoom(&mut self, larger: Option<bool>, tx: &mut Tx) {
        let zoom = match larger {
            Some(larger) => self.fit.step(self.prefs.zoom, larger),
            None => zoom::NORMAL,
        };
        if zoom != self.prefs.zoom {
            self.hold_line(tx);
            self.prefs.zoom = zoom;
            self.save_prefs();
        }
        tx.announce(format!("Size {zoom} percent"), LiveRegion::Polite);
        tx.instant();
    }

    pub(crate) fn save_prefs(&self) {
        // A window that cannot remember works all the same.
        if let Some(file) = &self.prefs_file {
            let own = self.prefs.told();
            if kept::save(file, &self.prefs_kept.borrow(), &own).is_ok() {
                self.prefs_kept.replace(own);
            }
        }
    }

    /// The window is there. The screen can be a smaller one than that of the last time.
    pub fn fit_screen(&mut self, tx: &mut Tx) {
        self.keeps_size = true;
        let screens = rune::displays().into_iter().map(|own| {
            let (across, down) = own.work_area().1;
            let points = |pixels: u32| (f64::from(pixels) / own.scale) as f32;
            (points(across), points(down))
        });
        let screens: Vec<_> = screens.collect();
        let Some(size) = self.prefs.size else { return };
        let fits = prefs::on_screen(size, &screens);
        if fits != size {
            tx.resize_window((fits.0.into(), fits.1.into()));
        }
    }

    /// Remembers how large the window is as it closes.
    fn keep_size(&mut self) {
        let (across, down) = self.sized.get();
        let size = (across.round() as u16, down.round() as u16);
        if self.keeps_size && self.prefs.opens_at() != (size.0.into(), size.1.into()) {
            self.prefs.size = Some(size);
            self.save_prefs();
        }
    }

    /// The window's title says what the session is at, as that of a terminal does.
    fn titled(&self) -> String {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live);
        // One that waits for an answer comes before what the session in front is at.
        if talk.is_none_or(|talk| talk.attention() != Attention::Asked)
            && let Some(own) = self.needed().first()
        {
            return Attention::Asked.title(&words::name(&own.folder), /*ascii*/ false);
        }
        let Some(talk) = talk else {
            return "Skel".into();
        };
        let folder = words::name(&talk.session.cwd);
        talk.attention().title(&folder, /*ascii*/ false)
    }

    /// Alerts the person where the session wants them and they look elsewhere, by the rules of the
    /// terminal.
    fn alerts(&mut self, tx: &mut Tx) {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live);
        let (state, card) = talk.map_or((Attention::Idle, None), |talk| {
            (talk.attention(), talk.front())
        });
        let now = self.began + Duration::from_secs_f64(self.clock.max(0.0));
        self.watch.focused = Some(self.focused);
        self.watch.at(state, card, now);
        if let Some(alert) = self.watch.due(now)
            && let Some(talk) = talk.filter(|talk| !talk.session.alerts.silent)
        {
            self.tell(Some((alert, words::name(&talk.session.cwd))));
        }
        if let Some(wait) = self.watch.wait(now) {
            tx.wake_at(self.clock + wait.as_secs_f64());
        }
    }

    fn tell(&self, alert: Option<(Alert, String)>) {
        if let Some(own) = &self.alert {
            own(alert);
        }
    }

    /// The person closes the window, or something else ends it. Every engine is let go.
    pub fn quit(&mut self) {
        self.keep_size();
        self.keep_draft();
        self.quit_asides();
        self.give_up();
        self.tell(None);
        self.panels.clear();
        self.leaving = true;
        self.send(Request::Quit);
        for engine in [self.engine.take(), self.desk.take()].into_iter().flatten() {
            engine.leave();
        }
    }

    /// One key of the whole window, wherever the keys go now.
    pub fn shortcut(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.dialog.is_some() || self.popup.is_open() || tx.key_repeat() {
            return false;
        }
        let Some(own) = crate::keys::ALL.iter().find(|own| own.matches(ev, tx)) else {
            // The next match, or the one before.
            return self.find.is_open() && opencode_feature_find::shortcut(self, ev, tx);
        };
        // With no tab to close it is the system's, which on a Mac closes the window by it.
        if !self.changes && std::ptr::eq(own, &keys::ALL[keys::CLOSE_TAB]) {
            return false;
        }
        (own.does)(self, tx);
        true
    }
}

/// A session in the list.
pub fn saved_key(id: &str) -> String {
    format!("saved-{id}")
}

/// The scrolling part of a question.
pub fn request_key(run: &Run, id: u64) -> String {
    format!("ask-request-{}-{id}", run.0)
}

/// What moves the message at this place among those that wait.
pub fn held_key(at: usize) -> String {
    format!("held-move-{at}")
}

/// How far it is from one of them to the next, in points.
pub const HELD: f32 = 28.0;

/// The keys of elements that others look for.
pub const FILTER: &str = "filter/input";
pub const KEYS: &str = "keys-table";
pub const LINES: &str = "changes-lines";
pub const CARD: &str = "ask-card";
pub const WHY: &str = "ask-why";

/// Whether nothing was said in this session, which is not saved then.
fn is_unsaved(talk: &Talk) -> bool {
    !talk.session.resumed && first(talk).is_none() && talk.told.is_empty() && talk.held.is_empty()
}

/// Puts `text` before what is written in `edit`.
fn give_back(edit: &mut TextEdit, text: &str) {
    let own = edit.text.trim();
    let text = match own.is_empty() {
        true => text.to_owned(),
        false => format!("{text}\n\n{own}"),
    };
    let focused = edit.focused;
    *edit = TextEdit::new(&text);
    edit.focused = focused;
}

/// Why a session ended, by the engine's last word on it or else by what became of the engine.
fn ended_by(over: Option<(u8, Option<String>)>, why: Option<String>) -> Option<String> {
    match over {
        Some((0, _)) => None,
        Some((_, error)) => error.or(why),
        None => Some(why.unwrap_or_else(|| "The engine stopped without saying why".into())),
    }
}

/// What a session is called: what was asked first.
pub fn title(talk: &Talk) -> String {
    first(talk).unwrap_or_else(|| "New session".into())
}

/// The first line of what was said first.
fn first(talk: &Talk) -> Option<String> {
    talk.feed
        .transcript()
        .messages
        .iter()
        .find_map(|own| match own {
            opencode_kit::model::Message::User { text, .. } => {
                Some(text.with_str(|own| own.lines().next().unwrap_or_default().to_owned()))
            }
            _ => None,
        })
}

pub fn setup(app: &mut App, waker: Waker) {
    app.view.setup(waker.clone(), false);
    opencode_code_view::register_syntax_waker(waker.clone());
    app.find.set_waker(waker.clone());
    app.wake = Some(waker);
}

pub fn poll(app: &mut App, now: f64, tx: &mut Tx) -> bool {
    let before = std::mem::replace(&mut app.clock, now);
    app.now_ms = now_ms();
    let mut changed = app.hear_desk(tx)
        | app.hear_errand(tx)
        | app.hear_engine(tx)
        | app.hear_asides(tx)
        | app.come(tx);
    changed |= app.poll_offers();
    changed |= app.poll_changes(before, tx);
    changed |= app.poll_beside(tx);
    changed |= app.poll_overview(tx);
    changed |= app.run_panels(tx);
    app.settle_filter(tx);
    changed |= app.poll_turns(before, tx);
    changed |= app.poll_news(app.focused, tx);
    changed |= app.poll_remarks();
    changed |= app.poll_bookmarks();
    app.poll_follow(tx);
    app.poll_font(tx);
    app.count_wait(tx);
    changed |= app.poll_chats();
    changed |= app.count_down(tx);
    changed |= app.wait_for_command(tx);
    // A question that something lay over is read once more when that is gone.
    let covered = app.covered();
    if std::mem::replace(&mut app.covered, covered) != covered {
        app.back(tx);
    }
    // From some moment on the answers of a question count, and then it says so.
    if let Some(card) = app.talk.as_ref().and_then(|talk| talk.cards.front()) {
        changed |= card.settling(before) && !card.settling(now);
    }
    if app.focused && app.talk.as_mut().is_some_and(Talk::looked) {
        changed = true;
    }
    app.alerts(tx);
    let title = app.titled();
    if title != app.title {
        tx.set_title(title.clone());
        app.title = title;
    }
    if app.changes && app.changes_shown.poll_highlights() {
        tx.instant();
        changed = true;
    }
    changed |= opencode_ui::popup::poll(app, tx);
    changed |= opencode_ui::toast::poll(app, now, tx);
    app.keys_closed &= app.edit.text == "?";
    app.arrive(tx);
    changed |= app.poll_find(tx);
    session_view::poll(app, now, tx) | changed
}

pub fn on_key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if opencode_ui::popup::key(app, ev, tx) {
        return true;
    }
    if app.takes_key(ev, tx) {
        return true;
    }
    if app.dialog == Some(Dialog::Settings) && keys::ALL[keys::SETTINGS].matches(ev, tx) {
        app.close_settings(tx);
        return true;
    }
    if app.dialog.is_some() {
        return app.page_keys(ev, tx);
    }
    if ev.key == Key::Escape && app.view.diagram.is_open() {
        session_view::diagram::close(app, tx);
        return true;
    }
    if app.shortcut(ev, tx) {
        return true;
    }
    if !tx.text_focused() && app.card_key(ev, tx) {
        return true;
    }
    if !tx.text_focused() && opencode_feature_find::dismiss_key(app, ev, tx) {
        return true;
    }
    if ev.key == Key::Escape && app.stage == Stage::Live && !tx.text_focused() {
        match app.over() {
            true => app.step_back(tx),
            false => app.interrupt(tx),
        }
        return true;
    }
    false
}

pub fn on_focus(app: &mut App, focused: bool, tx: &mut Tx) {
    app.focused = focused;
    if !focused {
        app.looks_away();
    } else {
        app.looks_back(tx);
        app.tell(None);
        app.back(tx);
        // They may have changed something elsewhere, or what kept the work from being brought back.
        if app.shows_changes() {
            app.ask_changes();
        }
        // They can have written to a file elsewhere.
        app.beside.stale();
    }
}

pub fn on_visibility(app: &mut App, visible: bool, tx: &mut Tx) {
    opencode_ui::toast::visibility(app, visible, tx);
    if visible {
        app.back(tx);
    }
}

/// Whether the engine would take `text` for a fault, as it takes no longer line.
fn is_too_long(text: &(impl serde::Serialize + ?Sized)) -> bool {
    let length = serde_json::to_string(text).map_or(usize::MAX, |line| line.len());
    length > MOST_UP - (1 << 10)
}

/// Draws the window again once an answer to `card` counts.
fn wake(card: &card::Card, tx: &mut Tx) {
    if let Some(from) = card.from() {
        tx.wake_at(from);
    }
}

/// The folder to offer again. The home folder is not a project: it holds logins, which some
/// profiles refuse to work beside. Whoever wants it can still write it.
fn last_folder(prefs: &Prefs, home: Option<&Path>) -> Option<PathBuf> {
    let last = prefs.folder.clone()?;
    (last.is_dir() && Some(last.as_path()) != home).then_some(last)
}

/// The close button. A turn that runs is stopped by it, which the person has to know.
pub fn on_close(app: &mut App, tx: &mut Tx) -> rune::CloseResponse {
    // Whoever closes it again while it asks means it.
    if app.stops(&Next::Quit) && app.dialog != Some(Dialog::Leave(Next::Quit)) {
        app.ask_to_leave(Next::Quit, tx);
        tx.instant();
        return rune::CloseResponse::Defer;
    }
    rune::CloseResponse::Close
}

/// Quit in the menu or the Dock of a Mac, which close no window first. It asks as closing does. When
/// the person logs out nothing waits for an answer, as with a signal.
#[cfg(target_os = "macos")]
pub fn on_quit_request(app: &mut App, why: rune::QuitReason, tx: &mut Tx) -> rune::QuitResponse {
    if why.is_session_end() || matches!(on_close(app, tx), rune::CloseResponse::Close) {
        return rune::QuitResponse::Quit;
    }
    rune::QuitResponse::Defer
}

/// The engines save their sessions and stop what they run before this process is gone.
pub fn on_quit(app: &mut App, done: rune::QuitCleanup, _: &mut Tx) {
    app.quit();
    let (seen, marks) = (app.seen.clone(), app.kept_marks.clone());
    std::thread::spawn(move || {
        while engine::running() > 0 || seen.is_writing() || marks.is_writing() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        done.finish();
    });
}

impl PopupHost for App {
    fn popup(&self) -> &Popup<Self> {
        &self.popup
    }
    fn popup_mut(&mut self) -> &mut Popup<Self> {
        &mut self.popup
    }
    fn knobs(&self) -> &Knobs {
        &self.knobs
    }
    fn clock(&self) -> f64 {
        self.clock
    }
    fn on_focus_taken(&mut self) {
        self.edit.focused = false;
    }
    fn over_modal(&self) -> bool {
        self.dialog.is_some()
    }
    /// Drawn in the window on a Mac too: a question has to know what lies over it, and the menus of
    /// the system are out of its sight.
    fn native_menus(&self) -> bool {
        false
    }
}

impl session_view::TimelineHost for App {
    fn knobs(&self) -> &Knobs {
        &self.knobs
    }
    fn clock(&self) -> f64 {
        self.clock
    }
    fn now_ms(&self) -> i64 {
        self.now_ms
    }
    fn active_session_id(&self) -> Option<&str> {
        self.talk.as_ref().map(|talk| talk.feed.name())
    }
    fn transcript(&self, session: &str) -> Option<&Transcript> {
        let feed = &self.talk.as_ref()?.feed;
        (session == feed.name()).then(|| feed.transcript())
    }
    fn transcript_version(&self, _: &str) -> Option<u64> {
        self.talk.as_ref().map(|talk| talk.feed.rev())
    }
    fn session_directory(&self, _: &str) -> Option<&str> {
        self.talk.as_ref()?.session.cwd.to_str()
    }
    fn is_session_live(&self, session: &str) -> bool {
        let own = |talk: &Talk| talk.feed.name() == session && talk.running();
        self.talk.as_ref().is_some_and(own)
    }
    fn timeline_busy(&self, _: &Transcript) -> bool {
        self.talk.as_ref().is_some_and(Talk::running)
    }
    fn working_label_for(&self, _: &str) -> Option<&'static str> {
        let talk = self.talk.as_ref()?;
        // While a question holds it up, the view says that instead.
        talk.doing(self.now_ms).filter(|_| !talk.held_up())
    }
    fn session_waiting(&self, _: &str) -> Option<Waiting> {
        let talk = self.talk.as_ref()?;
        talk.held_up().then_some(Waiting::Approval)
    }
    /// Steps are folded into rows that say what was done. The feed tells one that failed on a row of
    /// its own. The person can have every step stand open instead.
    fn timeline_detail(&self) -> Detail {
        let of = |placement, expanded| Activity {
            placement,
            expanded,
        };
        let step = match self.unfolded {
            true => of(Placement::Separate, true),
            false => of(Placement::Grouped, false),
        };
        let own = of(Placement::Separate, false);
        // Commands, changes, thoughts, subagents, notices, other tools, and words between them.
        Detail([step, step, step, own, own, step, own])
    }
    // What was found stands out where it is.
    fn find_row_version(&self, row: &str) -> u64 {
        self.find.row_version(row)
    }
    fn find_text_highlights(&self, p: &Pal, row: &str) -> Vec<TextHighlight> {
        self.find.text_highlights(p, row)
    }
    fn find_markdown_highlights(&self, p: &Pal, row: &str) -> Vec<(&[Range<usize>], Highlight)> {
        self.find.markdown_highlights(p, row)
    }
    fn find_row_hits(&self, row: &str) -> Option<(&[Vec<Range<usize>>], Option<usize>)> {
        self.find.row_hits(row)
    }
    fn turn_diffs(&self) -> bool {
        true
    }
    fn turn_diff(&self, _: &str, from: &str) -> turn_diff::State<'_> {
        let talk = self.talk.as_ref();
        match talk.and_then(|talk| talk.feed.turn_changes(from)) {
            Some(files) => turn_diff::State::Ready(files),
            None => turn_diff::State::Failed,
        }
    }
    fn timeline_highlighted_row(&self, session: &str) -> Option<&str> {
        self.marked_row(session)
    }
    fn on_timeline_selection_change(app: &mut Self, change: &SelectionChange, _: &mut Tx) {
        app.selects(change);
    }
    fn user_actions(&self, p: &Pal, _: &str, id: &str) -> Option<El> {
        let own = [
            crate::view::rewind_under(self, p, id),
            crate::view::rail::button(self, p, id),
        ];
        let own: Vec<El> = own.into_iter().flatten().collect();
        (!own.is_empty()).then(|| rune::row().gap(8.0).center_y().children(own))
    }
    fn user_actions_version(&self, _: &str, id: &str) -> u64 {
        let marked = self.talk.as_ref().map(|talk| talk.bookmarks.has(id));
        2 * marked.map_or(0, |marked| 1 + u64::from(marked)) + u64::from(self.can_rewind())
    }
    fn message_footer(&self, p: &Pal, info: &MessageFooterInfo<'_>) -> Vec<El> {
        crate::view::answers::under(self, p, info)
    }
    /// The view asks for footers once this is not zero. What is in one goes by its own turn, and by the
    /// bookmarks.
    fn message_footer_version(&self) -> u64 {
        let talk = self.talk.as_ref();
        1 + talk.map_or(0, |talk| talk.bookmarks.rev())
    }
    fn content_width(&self) -> f32 {
        let sides = if self.wide() { 48.0 } else { 32.0 };
        let room = crate::view::middle(self) - sides;
        self.prefs.width.content().min(room).max(240.0)
    }
    /// A fenced `ui` block is the model's code, and stays that.
    fn code_block_lang(&self, _: &str) -> bool {
        false
    }
    fn wrap_code_blocks(&self) -> bool {
        self.prefs.wrap
    }
    fn code_wrap_overrides(&self) -> Option<&HashMap<String, bool>> {
        Some(&self.wraps)
    }
    fn set_code_wrap_override(&mut self, block: String, wrap: Option<bool>) {
        match wrap {
            Some(wrap) => self.wraps.insert(block, wrap),
            None => self.wraps.remove(&block),
        };
    }
    fn focus_composer(&mut self, tx: &mut Tx) {
        self.write(tx);
    }
    /// Addresses on the web open in the browser once the person said so, and files of the session's
    /// folder beside the session. A model can write any other, which does nothing.
    fn open_link(&mut self, url: &str, tx: &mut Tx) {
        if is_web(url) {
            self.dialog = Some(Dialog::Link(url.into()));
            tx.instant();
        } else {
            self.open_named(url, tx);
        }
    }
    fn code_links(&self, _: &str, answer: &str, live: bool) -> Option<Named> {
        (!live).then(|| self.named_in(answer)).flatten()
    }
    fn code_links_version(&self, _: &str) -> u64 {
        self.names_version()
    }
    fn tool_row_action(&self, p: &Pal, _: &str, call: &tools::Call) -> Option<El> {
        crate::view::right::of_call(self, p, call)
    }
    fn tool_row_action_version(&self, id: &str) -> u64 {
        let talk = self.talk.as_ref();
        talk.and_then(|talk| talk.feed.took(id)).unwrap_or_default()
    }
    fn changed_file_actions(&self, p: &Pal, _: &str, file: ChangedFile, row: &str) -> Option<El> {
        crate::view::right::of_changed(self, p, file, row)
    }
    // What would start another program or write a file on a click.
    fn context_menu(
        &mut self,
        _: session_view::images::menu::MenuAt,
        _: rune::PointerPress,
        _: &mut Tx,
    ) {
    }
    fn open_file(&mut self, _: PathBuf) {}
    fn reveal_file(&mut self, _: &std::path::Path) -> bool {
        false
    }
    fn save_tool_output(&mut self, _: &str, id: &str, tx: &mut Tx) {
        self.open_output(id, tx);
    }
    session_view::delegate_view_state!(view);
}

/// Whether this is a plain address on the web: no file, no other program's, and nothing in it
/// that shows it as another one.
fn is_web(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let host = host.and_then(|own| own.split(['/', '?', '#']).next());
    host.is_some_and(|host| !host.is_empty() && !host.contains('@'))
        && url.chars().all(|c| c.is_ascii_graphic() && c != '\\')
}

impl ComposerHost for App {
    fn composer_edit(&self) -> &TextEdit {
        &self.edit
    }
    fn composer_edit_mut(&mut self) -> &mut TextEdit {
        &mut self.edit
    }
    fn composer_busy(&self) -> bool {
        self.talk.as_ref().is_some_and(Talk::running)
    }
    fn composer_send(&mut self, tx: &mut Tx) {
        match self.stage {
            Stage::Home => self.open_form(tx),
            _ => self.say(tx),
        }
    }
    fn composer_stop(&mut self, tx: &mut Tx) {
        self.interrupt(tx);
    }
    fn composer_placeholder(&self) -> String {
        match self.composer_busy() {
            true => "Send a message while Skel works".into(),
            false if self.talk.is_none() => "Describe a task. @ for files, / for commands".into(),
            false => "What should Skel do? @ for files, / for commands".into(),
        }
    }
    fn composer_spellcheck(&self) -> bool {
        self.prefs.spelling
    }
    fn composer_accepts_images(&self) -> bool {
        false
    }
    fn composer_has_extra_payload(&self) -> bool {
        !self.pasted.is_empty()
    }
    fn composer_before_editor(&self, p: &Pal) -> Option<El> {
        crate::view::chips(self, p)
    }
    fn composer_active_popup(&self) -> Option<&'static str> {
        self.offers_list()
    }
    fn composer_active_option(&self) -> Option<String> {
        let shown = !self.offers().is_empty();
        shown.then(|| offer_key(self.marked()))
    }
    fn composer_on_change(&mut self, tx: &mut Tx) {
        self.offered = 0;
        self.offers_closed = false;
        tx.follow_edge();
    }
    fn composer_toolbar_items(&self, p: &Pal, _: &str, _: bool) -> Vec<El> {
        crate::view::footer::toolbar(self, p)
    }
    fn composer_on_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.edit.is_composing() {
            return false;
        }
        if self.offers_key(ev, tx) || self.shortcut(ev, tx) || self.page_keys(ev, tx) {
            return true;
        }
        let own = matches!(keys::pressed(ev, tx), Some(own) if keys::is_other_way(&own));
        if own {
            if !tx.key_repeat() {
                match self.stage {
                    Stage::Home => self.open_form(tx),
                    _ => self.say_so(!self.prefs.cuts, tx),
                }
            }
            return true;
        }
        // Without a message the session begins all the same. The box sends nothing that is empty.
        let bare = !(ev.mods.shift || ev.mods.ctrl || ev.mods.alt || ev.mods.cmd);
        if ev.key == Key::Enter && bare && self.stage == Stage::Home {
            if !tx.key_repeat() {
                self.open_form(tx);
            }
            return true;
        }
        if ev.key == Key::Escape {
            match self.over() {
                true => self.step_back(tx),
                false if self.shows_keys() => {
                    self.keys_closed = true;
                    tx.instant();
                }
                false if self.escape_says_no() => drop(self.card_key(ev, tx)),
                false => self.interrupt(tx),
            }
            return true;
        }
        if let Some(up) = arrow_up(ev) {
            // The last message that was not told yet comes back first.
            if up
                && !self.has_draft()
                && let Some(text) = self.talk.as_mut().and_then(Talk::take_back)
            {
                self.give_back(&text);
                tx.instant();
                return true;
            }
            let scope = self.talk.as_ref().map(|talk| talk.feed.name().to_owned());
            let scope = scope.unwrap_or_default();
            if self.history.step(&mut self.edit, &scope, false, up) {
                tx.instant();
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
pub mod tests;
