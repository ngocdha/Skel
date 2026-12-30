//! What was pasted and stands beside the words in the message box: long text as a chip that is sent
//! whole, and pictures.
//!
//! A picture goes into a file, and the message names that. The model looks at it as at any other image,
//! with `read`, so there is no second way into the engine. The file is in the folder that the engine
//! names: commands of the session can read there and not write, and the engine removes it with the
//! session.

use std::io;
use std::io::Write as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use rune::ClipboardContent;
use rune::LiveRegion;
use rune::TextEdit;
use rune::Tx;
use session_view::composer::attachments;
use skel_events::Session;
use skel_events::attention::short;
use skel_events::one_row;

use crate::app::App;
use crate::app::Dialog;
use crate::app::Stage;
use crate::rich;

/// Text that is longer than either is folded. The box shows about eight lines before it scrolls.
const LINES: usize = 12;
const LONG: usize = 2_000;
/// The largest picture, in bytes, and the most of them in one message.
const LARGEST: usize = 10 << 20;
const PICTURES: usize = 10;
/// So many names are tried for a picture. A session has fewer.
const NAMES: usize = 1_000;
/// Where the text of a chip is changed.
pub const CHIP: &str = "chip-input";

/// The kinds of pictures that are taken: how each begins, and what its file is called.
const KINDS: [(&str, &[u8], &str); 2] = [
    ("image/png", b"\x89PNG\r\n\x1a\n", "png"),
    ("image/jpeg", b"\xff\xd8\xff", "jpg"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Holds {
    Text(String),
    /// Its file, and how large that is.
    Picture(PathBuf, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    /// No other chip of the message box has it.
    pub number: u64,
    pub holds: Holds,
}

impl Chip {
    /// What it is, in a few words.
    pub fn name(&self) -> String {
        match &self.holds {
            Holds::Text(own) => match own.lines().count() {
                0 | 1 => format!("Pasted text · {} characters", own.chars().count()),
                lines => format!("Pasted text · {lines} lines"),
            },
            Holds::Picture(_, size) => format!("Picture · {}", sized(*size)),
        }
    }

    /// The first words of a text, or the name of a picture's file.
    pub fn about(&self) -> String {
        match &self.holds {
            Holds::Text(own) => {
                let line = own.lines().find(|line| !line.trim().is_empty());
                let line: String = line.unwrap_or_default().trim().chars().take(200).collect();
                short(one_row(&line), 60)
            }
            Holds::Picture(own, _) => {
                one_row(&own.file_name().unwrap_or_default().to_string_lossy())
            }
        }
    }

    fn sent(&self) -> String {
        match &self.holds {
            Holds::Text(own) => own.trim_matches('\n').to_owned(),
            Holds::Picture(own, _) => format!("Look at this image: {}", own.display()),
        }
    }
}

fn sized(bytes: usize) -> String {
    match bytes >> 20 {
        0 => format!("{} KB", bytes.div_ceil(1 << 10)),
        _ => format!("{:.1} MB", bytes as f64 / f64::from(1 << 20)),
    }
}

/// The chips of one message box, in the order they came.
#[derive(Default)]
pub struct Pasted {
    chips: Vec<Chip>,
    last: u64,
    /// The text of the chip that is open, as the person changes it.
    pub edit: TextEdit,
    /// Why the last thing was not taken.
    pub refused: Option<String>,
}

impl Pasted {
    pub fn is_empty(&self) -> bool {
        self.chips.is_empty()
    }

    pub fn chips(&self) -> &[Chip] {
        &self.chips
    }

    pub fn chip(&self, number: u64) -> Option<&Chip> {
        self.chips.iter().find(|own| own.number == number)
    }

    fn add(&mut self, holds: Holds) {
        self.last += 1;
        let number = self.last;
        self.refused = None;
        self.chips.push(Chip { number, holds });
    }

    fn pictures(&self) -> usize {
        let own = |own: &&Chip| matches!(own.holds, Holds::Picture(..));
        self.chips.iter().filter(own).count()
    }

    /// The whole message: the words that were written, and then all that was pasted.
    pub fn whole(&self, written: &str) -> String {
        let written = written.trim().to_owned();
        let first = (!written.is_empty()).then_some(written);
        let all = first.into_iter().chain(self.chips.iter().map(Chip::sent));
        all.collect::<Vec<_>>().join("\n\n")
    }

    /// The same without the pictures.
    pub fn words(&self, written: &str) -> String {
        let texts = self.chips.iter();
        let texts = texts.filter(|own| matches!(own.holds, Holds::Text(_)));
        let chips = texts.cloned().collect();
        let own = Self {
            chips,
            ..Self::default()
        };
        own.whole(written)
    }

    /// Lets go of the pictures, whose files go with the session. Whether there were any.
    pub fn lose_pictures(&mut self) -> bool {
        let before = self.chips.len();
        self.chips.retain(|own| matches!(own.holds, Holds::Text(_)));
        self.chips.len() != before
    }
}

/// Whether so much text is folded into a chip.
fn is_long(text: &str) -> bool {
    text.len() > LONG && text.chars().count() > LONG || text.lines().count() > LINES
}

/// Text as it is written into a box. No line ends as on other systems.
fn cleaned(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Why this session can be shown no picture, in words that say what to do.
fn no_pictures(session: &Session) -> Option<&'static str> {
    match (session.images, &session.pictures) {
        (Some(true), Some(_)) => None,
        (Some(true), None) => Some(
            "Commands of this session cannot read the folder for pictures. Put the picture into the \
             project and name it with @.",
        ),
        _ => Some("This model takes no images, so the picture was not added."),
    }
}

/// Writes a picture into `folder`, for this person alone, under a name that nothing has yet.
fn keep(folder: &Path, bytes: &[u8], ending: &str) -> io::Result<PathBuf> {
    let mut all = std::fs::DirBuilder::new();
    all.recursive(true).mode(0o700).create(folder)?;
    let there = folder.symlink_metadata()?;
    if !there.is_dir() {
        return Err(io::Error::other("its folder is not a folder"));
    }
    for nth in 1..=NAMES {
        let file = folder.join(format!("pasted-{nth}.{ending}"));
        let mut options = std::fs::OpenOptions::new();
        // It is made anew or not at all, so it follows no link and replaces nothing.
        let options = options.write(true).create_new(true).mode(0o600);
        match options.open(&file) {
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
            Ok(mut own) => {
                if let Err(err) = own.write_all(bytes) {
                    let _ = std::fs::remove_file(&file);
                    return Err(err);
                }
                return Ok(file);
            }
        }
    }
    Err(io::Error::other("this session has too many already"))
}

impl App {
    /// Takes what was pasted into the message box. `false` leaves it to the box, which takes plain text.
    pub fn takes_paste(&mut self, content: &ClipboardContent, tx: &mut Tx) -> bool {
        self.pasted.refused = None;
        // An office program puts a picture of the text beside it.
        let words = attachments::is_rich_text_paste(content);
        if !words && let Some(own) = content.image() {
            self.paste_picture(own.png(), tx);
            return true;
        }
        let offered = attachments::clipboard_image_format(content.offered_types());
        if let Some((format, kind, _)) = offered.filter(|_| !words) {
            let known = KINDS.iter().any(|(own, ..)| *own == kind);
            if known {
                tx.read_clipboard_format(format, |app: &mut App, bytes, tx| match bytes {
                    Some(bytes) => app.paste_picture(&bytes, tx),
                    None => app.refuse_paste("The picture could not be read.".into(), tx),
                });
                return true;
            }
            if content.text().is_empty() {
                self.refuse_paste("Only PNG and JPEG pictures can be pasted.".into(), tx);
                return true;
            }
        }
        let rich = content.html().and_then(rich::markdown);
        let changed = rich.is_some();
        let text = cleaned(&rich.unwrap_or_else(|| content.text().to_owned()));
        if is_long(&text) {
            self.pasted.add(Holds::Text(text));
            let said = self.pasted.chips.last().map(Chip::name);
            tx.announce(said.unwrap_or_default(), LiveRegion::Polite);
            tx.follow_edge();
            return true;
        }
        if changed {
            self.edit.paste(&text);
            self.edit.mark_edited();
            tx.follow_edge();
        }
        changed
    }

    fn refuse_paste(&mut self, why: String, tx: &mut Tx) {
        self.pasted.refused = Some(why);
        tx.instant();
    }

    fn paste_picture(&mut self, bytes: &[u8], tx: &mut Tx) {
        let why = match self.keep_picture(bytes) {
            Ok(file) => {
                self.pasted.add(Holds::Picture(file, bytes.len()));
                tx.announce("Picture added".to_owned(), LiveRegion::Polite);
                return tx.follow_edge();
            }
            Err(why) => why,
        };
        self.refuse_paste(why, tx);
    }

    fn keep_picture(&self, bytes: &[u8]) -> Result<PathBuf, String> {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live);
        let talk = talk.ok_or("A picture can be added once the session is open.")?;
        if let Some(why) = no_pictures(&talk.session) {
            return Err(why.into());
        }
        let kind = KINDS
            .iter()
            .find(|(_, begins, _)| bytes.starts_with(begins));
        let (.., ending) = kind.ok_or("Only PNG and JPEG pictures can be pasted.")?;
        if bytes.len() > LARGEST {
            let (own, most) = (sized(bytes.len()), LARGEST >> 20);
            return Err(format!(
                "The picture has {own}. Those of up to {most} MB can be pasted."
            ));
        }
        if self.pasted.pictures() >= PICTURES {
            return Err(format!("A message takes {PICTURES} pictures at most."));
        }
        let folder = talk.session.pictures.as_deref().unwrap_or(Path::new(""));
        keep(folder, bytes, ending).map_err(|err| format!("The picture could not be kept: {err}"))
    }

    /// Whether the person began a message, in words or by pasting.
    pub fn has_draft(&self) -> bool {
        !self.edit.text.is_empty() || !self.pasted.is_empty()
    }

    /// Puts all text that was pasted into the box itself, where a draft is kept. Pictures go with their
    /// session.
    pub fn unfold_pasted(&mut self) {
        let mut own = std::mem::take(&mut self.pasted);
        for chip in &own.chips {
            if let Holds::Picture(file, _) = &chip.holds {
                let _ = std::fs::remove_file(file);
            }
        }
        own.lose_pictures();
        if !own.is_empty() {
            let focused = self.edit.focused;
            self.edit = TextEdit::new(&own.whole(&self.edit.text));
            self.edit.focused = focused;
        }
    }

    /// Opens a chip, to read and to change it.
    pub fn open_chip(&mut self, number: u64, tx: &mut Tx) {
        let Some(chip) = self.pasted.chip(number) else {
            return;
        };
        if let Holds::Text(text) = &chip.holds {
            self.pasted.edit = TextEdit::new(text);
            self.pasted.edit.focused = true;
            tx.focus_when_shown(CHIP, false);
        }
        self.edit.focused = false;
        self.dialog = Some(Dialog::Pasted(number));
        tx.instant();
    }

    /// Back to the message box, and the chip as it was.
    pub fn close_chip(&mut self, tx: &mut Tx) {
        self.pasted.edit = TextEdit::new("");
        self.dialog = None;
        self.write(tx);
        tx.instant();
    }

    /// Keeps what the person made of a chip. One without words is gone.
    pub fn save_chip(&mut self, number: u64, tx: &mut Tx) {
        let text = self.pasted.edit.text.clone();
        if text.trim().is_empty() {
            return self.drop_chip(number, tx);
        }
        let own = self.pasted.chips.iter_mut();
        for chip in own.filter(|own| own.number == number) {
            chip.holds = Holds::Text(text.clone());
        }
        self.close_chip(tx);
    }

    /// Puts the text of the open chip where the caret of the message is.
    pub fn insert_chip(&mut self, number: u64, tx: &mut Tx) {
        let text = self.pasted.edit.text.clone();
        self.pasted.chips.retain(|own| own.number != number);
        self.edit.insert(&text);
        self.close_chip(tx);
    }

    /// Takes a chip out of the message, and its file from the disk.
    pub fn drop_chip(&mut self, number: u64, tx: &mut Tx) {
        let gone = self.pasted.chips.extract_if(.., |own| own.number == number);
        for own in gone {
            if let Holds::Picture(file, _) = own.holds {
                let _ = std::fs::remove_file(file);
            }
        }
        self.pasted.refused = None;
        tx.announce("Removed".to_owned(), LiveRegion::Polite);
        self.close_chip(tx);
    }
}

#[cfg(test)]
#[path = "pasted_tests.rs"]
mod tests;
