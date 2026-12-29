//! What passes between a session and the terminal that shows it.
//!
//! The session keeps the whole state of the interface and draws it. The terminal's side writes
//! what it is sent and passes on what the person does, so a terminal can go away and another one
//! take its place without anything being lost but the keys still on their way. In an ordinary
//! session both sides are threads of one process. In one that can detach a socket is between them.

use std::io;
use std::io::Read;
use std::io::Write;

use crossterm::event::KeyEvent;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Way;
use crate::style::Paint;

/// The number of this protocol. Another one means that the two sides cannot talk.
pub const WIRE: u32 = 1;
/// The largest message taken. A page of a long turn is a few megabytes.
const MOST: usize = 256 << 20;

/// From the session to the terminal, in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Down {
    /// Text to write. [`Up::Drawn`] says that it is on the screen, and only then comes the next.
    Frame {
        number: u64,
        text: String,
    },
    /// Text to write that no answer is waited for.
    Say(String),
    Copy(String),
    /// The person keeps `text` in the file they named `to`, and [`Up::Copied`] says what came of
    /// it. A Skel from before this ends at a message it does not know, so only a terminal whose
    /// [`Look::files`] says that it knows this one is sent it.
    Write {
        text: String,
        to: String,
    },
    /// The person writes this in their editor, and [`Up::Edited`] brings it back.
    Editor(String),
    /// The process stops until its shell continues it, and then says [`Up::Back`].
    Suspend,
    /// The session ends. The terminal is the person's again, and [`Down::Over`] follows from a
    /// session of its own process.
    Leave {
        farewell: Option<String>,
    },
    /// The session goes on without this terminal.
    Detached {
        farewell: String,
    },
    /// Another terminal has it now.
    Taken,
    /// The session's process is done.
    Over {
        code: u8,
        error: Option<String>,
    },
}

/// From the terminal to the session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Up {
    /// The terminal is ready to be drawn on.
    Here(Look),
    Key(KeyEvent),
    Paste(String),
    Resize(u16, u16),
    /// The window got the focus, or lost it.
    Focus(bool),
    Drawn(u64),
    /// What came of a copy or of writing a file, for the person.
    Copied(String),
    Edited {
        text: String,
        size: (u16, u16),
    },
    Back {
        size: (u16, u16),
    },
    /// The terminal is gone.
    Gone,
}

/// What a terminal is like.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Look {
    pub(crate) size: (u16, u16),
    /// What the person typed while it was asked.
    pub(crate) typed: String,
    pub(crate) paint: Paint,
    /// What alerts the person there.
    pub(crate) way: Way,
    /// It garbles a title that is not plain.
    pub(crate) ascii: bool,
    pub(crate) tmux: bool,
    /// It opens an address that is clicked. A Skel from before this does not say.
    #[serde(default)]
    pub(crate) links: bool,
    /// It knows [`Down::Write`]. A Skel from before this does not say.
    #[serde(default)]
    pub(crate) files: bool,
    /// It said that it tells Shift+Enter from Enter. A Skel from before this does not say.
    #[serde(default)]
    pub(crate) shift_enter: bool,
    /// It said that it draws an emoji made of others as one sign. A Skel from before this does not.
    #[serde(default)]
    pub(crate) joins: bool,
}

/// Writes `message`: its length, then itself.
pub(crate) fn send(to: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let length = u32::try_from(body.len()).map_err(io::Error::other)?;
    let mut whole = length.to_le_bytes().to_vec();
    whole.extend(body);
    to.write_all(&whole)?;
    to.flush()
}

pub(crate) fn receive<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<T> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MOST {
        return Err(io::Error::other("a message is too long"));
    }
    // Not all at once: the length may be a lie.
    let mut body = vec![];
    from.take(length as u64).read_to_end(&mut body)?;
    if body.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&body)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use crossterm::event::KeyModifiers;

    #[test]
    fn a_message_comes_back_whole() {
        let key = KeyEvent::new(KeyCode::Char('ự'), KeyModifiers::CONTROL);
        let messages = [Up::Key(key), Up::Paste("a\n\u{1b}b".into()), Up::Drawn(7)];
        let mut bytes = vec![];
        for message in &messages {
            send(&mut bytes, message).unwrap();
        }
        let mut from = &bytes[..];
        for message in &messages {
            assert_eq!(&receive::<Up>(&mut from).unwrap(), message);
        }
        assert!(receive::<Up>(&mut from).is_err());
        // Cut short, too long, and no message at all.
        assert!(receive::<Up>(&mut &bytes[..bytes.len() / 3]).is_err());
        assert!(receive::<Up>(&mut &[0xff; 8][..]).is_err());
        assert!(receive::<Up>(&mut &[2, 0, 0, 0, b'{', b'}'][..]).is_err());
    }

    #[test]
    fn a_file_to_write_comes_back_whole() {
        let write = Down::Write {
            text: "# né\n\u{1b}]52;c;eA==\u{7}".into(),
            to: "~/my notes.md".into(),
        };
        let mut bytes = vec![];
        send(&mut bytes, &write).unwrap();
        assert_eq!(receive::<Down>(&mut &bytes[..]).unwrap(), write);
    }

    /// Why no new message goes to a side that did not say that it knows it: what a side does not
    /// know ends its reading, which reads to the other one as a connection that broke.
    #[test]
    fn a_message_that_is_not_known_is_an_error() {
        let mut bytes = vec![];
        send(&mut bytes, &serde_json::json!({"Someday": {"text": "a"}})).unwrap();
        assert!(receive::<Down>(&mut &bytes[..]).is_err());
        assert!(receive::<Up>(&mut &bytes[..]).is_err());
    }

    /// So a side says what it knows as it comes, in a field that an older one passes over and
    /// that reads as "no" where an older one left it out.
    #[test]
    fn two_versions_understand_what_a_terminal_is_like() {
        let look = |more: &str| {
            let paint = serde_json::to_string(&Paint::detect(None, None)).unwrap();
            format!(
                r#"{{"size":[80,24],"typed":"","paint":{paint},"way":"Bell","ascii":false,"tmux":false{more}}}"#
            )
        };
        let older: Look = serde_json::from_str(&look("")).unwrap();
        assert!(!older.files && !older.links);
        let newer: Look = serde_json::from_str(&look(r#","links":true,"files":true"#)).unwrap();
        assert!(newer.files && newer.links);
        // One that says more than this version knows is still read.
        let later: Look = serde_json::from_str(&look(r#","files":true,"someday":1"#)).unwrap();
        assert!(later.files);
        // And a message that both know is the same bytes as before files.
        assert_eq!(
            serde_json::to_string(&Down::Copy("a".into())).unwrap(),
            r#"{"Copy":"a"}"#
        );
        assert_eq!(
            serde_json::to_string(&Up::Copied("a".into())).unwrap(),
            r#"{"Copied":"a"}"#
        );
    }
}
