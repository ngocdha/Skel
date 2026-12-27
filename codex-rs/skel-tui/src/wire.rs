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
    /// What came of a copy, for the person.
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
}
