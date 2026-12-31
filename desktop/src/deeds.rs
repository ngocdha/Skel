//! What the person can have the window do, in one list: `/` in the message box offers what has a
//! name there, and the palette has all of it. The names are those of the terminal where it has them.

use crate::app::App;
use crate::app::Known;
use crate::app::Next;
use crate::app::Stage;
use crate::app::Tab;
use crate::keys;
use crate::prefs::Look;
use crate::talk::Talk;
use crate::view::footer;
use rune::Tx;

pub struct Deed {
    /// What follows the `/`, or nothing where only the palette has it.
    pub name: &'static str,
    pub words: &'static str,
    /// Its shortcut, by the place among them.
    pub key: Option<usize>,
    /// Whether there is something to do it to now.
    pub can: fn(&App) -> bool,
    pub does: fn(&mut App, &mut Tx),
}

impl Deed {
    pub fn caps(&self) -> Vec<String> {
        self.key.map(|at| keys::ALL[at].caps()).unwrap_or_default()
    }
}

fn live(app: &App) -> bool {
    app.stage == Stage::Live && !app.is_leaving()
}

fn talks(app: &App, own: fn(&Talk) -> bool) -> bool {
    live(app) && talked(app, own)
}

/// The same for what can be done with a session that is over too.
fn talked(app: &App, own: fn(&Talk) -> bool) -> bool {
    app.talk.as_ref().is_some_and(own)
}

const fn own(
    name: &'static str,
    words: &'static str,
    key: Option<usize>,
    can: fn(&App) -> bool,
    does: fn(&mut App, &mut Tx),
) -> Deed {
    Deed {
        name,
        words,
        key,
        can,
        does,
    }
}

/// Those that are used most come first.
pub static ALL: [Deed; 45] = [
    own(
        "next",
        "Go to the session that needs you",
        Some(keys::NEEDED),
        |app| !app.needed().is_empty(),
        App::go_needed,
    ),
    own("new", "New session", Some(keys::NEW), |_| true, App::fresh),
    own(
        "changes",
        "Show the changes",
        Some(keys::CHANGES),
        |app| app.talk.is_some(),
        App::toggle_changes,
    ),
    own(
        "commit",
        "Commit the changes",
        None,
        App::can_commit,
        App::go_commit,
    ),
    own(
        "rewind",
        "Rewind to before an earlier message",
        None,
        App::can_rewind,
        App::rewind,
    ),
    own(
        "again",
        "Answer the last message again",
        None,
        App::can_rewind,
        App::answer_again,
    ),
    own(
        "aside",
        "Ask something in a side chat",
        None,
        App::can_ask_beside,
        App::ask_beside,
    ),
    own(
        "export",
        "Export the conversation as Markdown",
        None,
        App::can_export,
        App::ask_export,
    ),
    own(
        "",
        "Show tokens and cost by model and day",
        None,
        |_| true,
        |app, tx| app.open_settings(Tab::Usage, tx),
    ),
    own(
        "wide",
        "Give the right side the full width",
        Some(keys::WHOLE),
        |app| app.talk.is_some() && app.wide() && !app.over(),
        App::grow,
    ),
    own(
        "output",
        "Show the output of the last command",
        None,
        |app| talked(app, |talk| talk.feed.commands().next().is_some()),
        App::open_last_output,
    ),
    own(
        "files",
        "Show the files in the session's folder",
        None,
        |app| app.talk.is_some(),
        App::open_tree,
    ),
    own(
        "editor",
        "Open the file on the right in its default app",
        None,
        App::can_open_outside,
        App::open_outside,
    ),
    own(
        "follow",
        "Follow new output, or stop following it",
        None,
        |app| app.talk.is_some(),
        App::toggle_follow,
    ),
    own(
        "bookmark",
        "Add or remove a bookmark on the current message or the last answer",
        None,
        |app| app.at_hand().is_some(),
        App::bookmark_here,
    ),
    own(
        "",
        "Save the message as a prompt",
        None,
        |app| !app.pasted.words(&app.edit.text).is_empty(),
        App::name_prompt,
    ),
    own(
        "find",
        "Find in the session",
        Some(keys::FIND),
        |app| app.talk.is_some(),
        App::open_find,
    ),
    own(
        "",
        "Go to your previous message",
        Some(keys::BEFORE),
        App::has_own_messages,
        App::go_before,
    ),
    own(
        "",
        "Go to your next message",
        Some(keys::AFTER),
        App::has_own_messages,
        App::go_after,
    ),
    own(
        "",
        "Go to what is new since you last looked",
        None,
        |app| app.new_from().is_some(),
        App::go_to_news,
    ),
    own(
        "",
        "Comment on the last answer",
        Some(keys::COMMENT),
        live,
        App::comment_here,
    ),
    own(
        "",
        "Send your comments",
        None,
        |app| live(app) && app.notes.count() > 0,
        App::send_notes,
    ),
    own(
        "model",
        "Choose the model for a new session",
        None,
        |app| !app.profiles().is_empty(),
        App::pick_model,
    ),
    own(
        "effort",
        "Set how hard the model thinks",
        None,
        |app| talks(app, |talk| !talk.session.efforts.is_empty()),
        footer::effort_menu,
    ),
    own(
        "read-only",
        "Turn read-only on or off: no edits, no network, no approvals",
        Some(keys::READ_ONLY),
        |app| talks(app, |talk| !talk.running()),
        App::read_only,
    ),
    own(
        "ps",
        "List background commands, see their output or stop one",
        None,
        |app| talks(app, |talk| !talk.feed.background().is_empty()),
        App::open_overview,
    ),
    own(
        "status",
        "Show running commands, changed files, permissions and usage",
        None,
        |app| app.talk.is_some(),
        App::open_overview,
    ),
    own(
        "open",
        "Show all steps, or fold them",
        Some(keys::STEPS),
        |app| app.talk.is_some(),
        App::unfold,
    ),
    own(
        "copy",
        "Copy the last answer",
        None,
        |app| app.talk.as_ref().is_some_and(|talk| talk.answer.is_some()),
        |app, tx| app.copy_answer(tx),
    ),
    own(
        "compact",
        "Compact: replace the older conversation with a summary",
        None,
        |app| talks(app, |talk| !talk.running()),
        App::compact,
    ),
    own(
        "settings",
        "Settings",
        Some(keys::SETTINGS),
        |_| true,
        |app, tx| app.open_settings(Tab::General, tx),
    ),
    own(
        "rename",
        "Rename this session",
        None,
        App::is_listed,
        App::ask_own_name,
    ),
    own(
        "",
        "Show archived sessions",
        None,
        |app| matches!(&app.known, Known::Is(home) if home.archived),
        |app, tx| app.open_settings(Tab::Archived, tx),
    ),
    own(
        "help",
        "Show the keyboard shortcuts",
        None,
        |_| true,
        App::ask_keys,
    ),
    own(
        "leave",
        "Close this session; you can resume it later",
        None,
        live,
        |app, tx| app.go(Next::Home, tx),
    ),
    own(
        "quit",
        "Close the window",
        Some(keys::QUIT),
        |_| true,
        |app, tx| app.go(Next::Quit, tx),
    ),
    own(
        "",
        "Show or hide the list of sessions",
        Some(keys::SIDE),
        |_| true,
        App::toggle_side,
    ),
    own(
        "",
        "Choose the folder",
        None,
        |app| app.stage == Stage::Home && app.form.resume.is_none(),
        App::open_folders,
    ),
    own(
        "",
        "Providers: sign in, add an API key or a model",
        None,
        |_| true,
        |app, tx| app.open_settings(Tab::Providers, tx),
    ),
    own(
        "",
        "Copy the command that resumes this session",
        None,
        |app| app.talk.is_some(),
        |app, tx| {
            if let Some(talk) = &app.talk {
                tx.copy(talk.session.resume());
            }
        },
    ),
    own(
        "",
        "Theme: system",
        None,
        |app| app.prefs.look != Look::System,
        |app, tx| app.set_look(Look::System, tx),
    ),
    own(
        "",
        "Theme: light",
        None,
        |app| app.prefs.look != Look::Light,
        |app, tx| app.set_look(Look::Light, tx),
    ),
    own(
        "",
        "Theme: dark",
        None,
        |app| app.prefs.look != Look::Dark,
        |app, tx| app.set_look(Look::Dark, tx),
    ),
    own(
        "",
        "Style: default",
        None,
        |app| app.prefs.minimal,
        |app, tx| app.set_minimal(false, tx),
    ),
    own(
        "",
        "Style: minimal",
        None,
        |app| !app.prefs.minimal,
        |app, tx| app.set_minimal(true, tx),
    ),
];

/// The one that is called `name` after a `/`, also by what other tools call it.
pub fn named(name: &str) -> Option<&'static Deed> {
    let name = match name {
        "clear" => "new",
        "exit" => "quit",
        "keys" => "help",
        "diff" => "changes",
        "config" => "settings",
        name => name,
    };
    ALL.iter()
        .find(|own| !own.name.is_empty() && own.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_a_command_and_stands_for_one_deed() {
        for own in ALL.iter().filter(|own| !own.name.is_empty()) {
            let typed = format!("/{}", own.name);
            assert_eq!(crate::words::command(&typed), Some(typed.as_str()));
            assert_eq!(ALL.iter().filter(|other| other.name == own.name).count(), 1);
            assert_eq!(named(own.name).map(|own| own.words), Some(own.words));
        }
        assert!(named("").is_none() && named("usage").is_none());
        assert_eq!(named("clear").map(|own| own.name), Some("new"));
    }
}
