//! Skel's terminal interface. It knows the engine only through [`Event`] and [`Request`]: the
//! caller sends what happened and is called with what the person wants.
//!
//! The screen, the composer, the file mentions and the pacing of a streamed answer are forked
//! from the interface of [Localix CLI](https://github.com/localixai/localix-cli) at `e3b60d9`
//! (MIT). The header, the composer's borders and the footer began after
//! [pi-open-tui](https://github.com/OldSuns/pi-open-tui) at `6b52d27` (MIT). See the `NOTICE`.
//!
//! One thread owns the terminal. Finished blocks go into the terminal's own scrollback once, and
//! only a small live area at the bottom is redrawn. Everything drawn is a function of the state,
//! a width and a moment, so the tests read it without a terminal.

mod answer;
mod app;
mod approval;
mod attention;
mod cells;
mod clipboard;
mod composer;
mod failure;
mod file;
mod footer;
mod git;
mod header;
#[cfg(feature = "headless")]
pub mod headless;
mod help;
mod keys;
mod live;
mod logo;
mod markdown;
mod mend;
mod pace;
mod panel;
mod preview;
mod printable;
mod relay;
mod saved;
mod screen;
mod status;
#[cfg(feature = "headless")]
pub mod still;
mod style;
mod terminal;
mod terms;
mod text;
mod thought;
mod tool;
mod ui;
mod wire;
mod wrap;

pub use approval::plainly;
#[cfg(unix)]
pub use relay::Left;
#[cfg(unix)]
pub use relay::attach;
pub use saved::Mention;
pub use saved::Runs;
pub use saved::Saved;
pub use saved::sessions;
pub use skel_events::Alert;
pub use skel_events::Alerts;
pub use skel_events::Ask;
pub use skel_events::Cause;
pub use skel_events::Change;
pub use skel_events::Compacted;
pub use skel_events::Edit;
pub use skel_events::End;
pub use skel_events::Event;
pub use skel_events::Finish;
pub use skel_events::Parts;
pub use skel_events::Permissions;
pub use skel_events::Piece;
pub use skel_events::Reading;
pub use skel_events::Request;
pub use skel_events::Retry;
pub use skel_events::Said;
pub use skel_events::Session;
pub use skel_events::Subject;
pub use skel_events::Theme;
pub use skel_events::Tool;
pub use skel_events::Usage;
pub use skel_events::Way;
pub use skel_events::named;
pub use skel_events::printable;
pub use skel_events::quoted;
pub use terminal::lend;
pub use terminal::recover;
pub use terminal::restore;
pub use ui::Claim;
pub use ui::Entrance;
pub use ui::Last;
pub use ui::Ui;
pub use ui::Visitor;
pub use ui::host;
pub use ui::start;
pub use wire::WIRE;
