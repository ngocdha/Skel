//! Styled text: the few types the interface draws with.

use std::collections::HashSet;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::PoisonError;

/// The interface's colours by what they mean. [`crate::style::Paint`] picks the shades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hue {
    /// The axis of Skel's logo: the brand and whatever has focus.
    Rust,
    /// Done, added.
    Moss,
    /// Waiting on the person.
    Ochre,
    /// Failed, removed.
    Brick,
    /// Code, paths and names.
    Slate,
    /// The ground behind what the person said. Drawn only as a background, as are the next four.
    Panel,
    /// The ground of a line a change adds, and of the words in it that are new.
    Added,
    AddedWords,
    /// The same for a line it takes away.
    Removed,
    RemovedWords,
}

/// A web address that a click on the text opens, as the terminal is given it: printable ASCII, and
/// nothing that could end the sequence it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Link(&'static str);

/// Longer addresses are not made links: some terminals take no more.
const LONGEST: usize = 2_000;

impl Link {
    /// `None` for anything but the web. A click on a file would open it with whatever its kind is
    /// opened with, and the model may have written it.
    pub(crate) fn new(address: &str) -> Option<Self> {
        // Each address is kept for as long as Skel runs, once, so that a style stays as small as a
        // colour and goes with the text wherever that is broken into rows.
        static KEPT: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Mutex::default);
        let lower = address.get(..8.min(address.len()))?.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return None;
        }
        let mut safe = String::with_capacity(address.len());
        for byte in address.bytes() {
            match byte {
                0x21..=0x7e => safe.push(char::from(byte)),
                _ => safe.push_str(&format!("%{byte:02X}")),
            }
        }
        if safe.len() > LONGEST {
            return None;
        }
        let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(own) = kept.get(safe.as_str()) {
            return Some(Self(own));
        }
        let own: &'static str = Box::leak(safe.into_boxed_str());
        kept.insert(own);
        Some(Self(own))
    }

    pub(crate) fn address(self) -> &'static str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Style {
    pub(crate) fg: Option<Hue>,
    pub(crate) bg: Option<Hue>,
    pub(crate) link: Option<Link>,
    /// A set of the constants below.
    pub(crate) marks: u8,
}

pub(crate) const BOLD: u8 = 1;
pub(crate) const DIM: u8 = 1 << 1;
pub(crate) const ITALIC: u8 = 1 << 2;
pub(crate) const UNDERLINED: u8 = 1 << 3;
pub(crate) const REVERSED: u8 = 1 << 4;
pub(crate) const STRUCK: u8 = 1 << 5;

impl Style {
    pub(crate) const fn new() -> Self {
        Self {
            fg: None,
            bg: None,
            link: None,
            marks: 0,
        }
    }

    #[must_use]
    pub(crate) const fn fg(mut self, hue: Hue) -> Self {
        self.fg = Some(hue);
        self
    }

    #[must_use]
    pub(crate) const fn on(mut self, hue: Hue) -> Self {
        self.bg = Some(hue);
        self
    }

    #[must_use]
    pub(crate) const fn with(mut self, marks: u8) -> Self {
        self.marks |= marks;
        self
    }

    /// A click on it opens `link`.
    #[must_use]
    pub(crate) const fn to(mut self, link: Option<Link>) -> Self {
        self.link = link;
        self
    }

    /// `over` laid on this style: its colours win, and the marks of both stay.
    #[must_use]
    pub(crate) fn patch(self, over: Self) -> Self {
        Self {
            fg: over.fg.or(self.fg),
            bg: over.bg.or(self.bg),
            link: over.link.or(self.link),
            marks: self.marks | over.marks,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) content: String,
    pub(crate) style: Style,
}

impl Span {
    pub(crate) fn styled(content: impl Into<String>, style: Style) -> Self {
        Self {
            content: content.into(),
            style,
        }
    }

    pub(crate) fn raw(content: impl Into<String>) -> Self {
        Self::styled(content, Style::new())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) spans: Vec<Span>,
    /// The terminal wraps it when it is printed, so that a copy of it has no break in it: code, and
    /// a command.
    pub(crate) whole: bool,
    /// It stands for rows that are left out, which a key shows.
    pub(crate) folds: bool,
}

impl Line {
    pub(crate) fn styled(content: impl Into<String>, style: Style) -> Self {
        Span::styled(content, style).into()
    }

    /// Not to be broken into rows.
    #[must_use]
    pub(crate) fn whole(mut self) -> Self {
        self.whole = true;
        self
    }

    /// In place of rows that are left out.
    #[must_use]
    pub(crate) fn folding(mut self) -> Self {
        self.folds = true;
        self
    }

    /// The text without its styles.
    pub(crate) fn plain(&self) -> String {
        self.spans
            .iter()
            .map(|span| span.content.as_str())
            .collect()
    }

    /// The line with `style` under every span.
    #[must_use]
    pub(crate) fn under(mut self, style: Style) -> Self {
        for span in &mut self.spans {
            span.style = style.patch(span.style);
        }
        self
    }
}

impl From<Span> for Line {
    fn from(span: Span) -> Self {
        Self {
            spans: vec![span],
            ..Self::default()
        }
    }
}

impl From<Vec<Span>> for Line {
    fn from(spans: Vec<Span>) -> Self {
        Self {
            spans,
            ..Self::default()
        }
    }
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        // An empty line has no span, as one that was never written to.
        let spans = (!text.is_empty()).then(|| Span::raw(text));
        spans.map(Self::from).unwrap_or_default()
    }
}

impl From<&str> for Line {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}
