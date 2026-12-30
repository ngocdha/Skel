//! What the person has to say on lines of the changes. The comments are collected beside the lines
//! and go to the model as one message, with those on its answers ([`crate::answers`]). The view of
//! the changes is OpenCode's, and so is what it asks of whoever keeps the comments ([`LineNotes`]).

use std::hash::DefaultHasher;
use std::hash::Hash as _;
use std::hash::Hasher as _;

use opencode_code_view::diff::DiffDocState;
use opencode_code_view::notes::Handoff;
use opencode_code_view::notes::LineNotes;
use opencode_code_view::notes::LineRange;
use opencode_code_view::notes::diff_range;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::style;
use opencode_ui::widgets::button;
use rune::El;
use rune::TextEdit;
use rune::TextSelection;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::diff::FileDiff;
use rune_kit::diff::Side;
use skel_events::one_row;

use crate::answers::Marks;
use crate::answers::Passage;
use crate::answers::Remark;
use crate::app::App;
use crate::changes::Sheet;

/// The box of a comment that is being written.
pub const NOTE: &str = "note";
/// The most lines of the change that a comment repeats.
const QUOTED: usize = 12;

/// The lines a comment is about.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// The change, as the view names it.
    pub file: String,
    pub range: LineRange,
}

impl Place {
    fn is_under(&self, file: &str, side: Side, line: u32) -> bool {
        self.file == file && self.range.anchor_side() == side && self.range.anchor_line() == line
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    at: Place,
    /// The lines as they were when the comment was made: a later change moves them.
    quoted: Vec<String>,
    said: String,
}

#[derive(Default)]
pub struct Notes {
    all: Vec<Note>,
    /// The one that is being written, and where it goes.
    pub writes: Option<Place>,
    pub edit: TextEdit,
    /// The lines that are marked in the changes.
    marked: Option<Place>,
    /// The pointer has not moved since a box opened or closed.
    still: bool,
    /// Those on answers.
    remarks: Vec<Remark>,
    /// What the one that is being written there is about, and its words.
    pub on: Option<Passage>,
    pub words: TextEdit,
    /// The person wrote there last, and not in the message box.
    pub goes_on: bool,
    /// They wrote a comment on a line last.
    pub on_line: bool,
    /// What is selected in the session.
    pub selected: Option<TextSelection>,
    /// Why there was nothing to comment on, and until when that is said.
    pub refused: Option<(&'static str, f64)>,
}

impl Notes {
    /// How many are kept on the changes.
    pub fn len(&self) -> usize {
        self.all.len()
    }

    /// The places of all comments, that of the one that is being written too.
    pub fn places(&mut self) -> impl Iterator<Item = &mut Place> {
        let all = self.all.iter_mut().map(|own| &mut own.at);
        all.chain(&mut self.writes)
    }

    /// How many are kept, wherever they were made.
    pub fn kept(&self) -> usize {
        self.all.len() + self.remarks.len()
    }

    /// How many the message has if it is sent now. Those that are being written go along.
    pub fn count(&self) -> usize {
        let has = |edit: &TextEdit| usize::from(!edit.text.trim().is_empty());
        self.kept() + has(&self.edit) + has(&self.words)
    }

    /// Those on answers, and those on the changes: what each is about, and what it says.
    pub fn remarks(&self) -> impl Iterator<Item = (String, &str)> {
        self.remarks.iter().map(|own| {
            let about = format!("{}{}", own.on.whole(), one_line(&own.on.quoted));
            (about, own.said.as_str())
        })
    }

    /// The last one is the one that is being written, which is sent with them.
    pub fn on_lines(&self) -> impl Iterator<Item = (String, &str)> {
        let place = |own: &Place| format!("{}, {}:", own.file, numbers(own.range));
        let all = self.all.iter().map(move |own| {
            let about = format!("{} {}", place(&own.at), one_line(&own.quoted));
            (about, own.said.as_str())
        });
        let said = self.edit.text.trim();
        let writes = self.writes.iter().filter(move |_| !said.is_empty());
        all.chain(writes.map(move |at| (place(at), said)))
    }

    /// Begins a comment on `line`, or on the marked lines if it is one of them.
    fn begin(&mut self, file: &str, side: Option<Side>, line: u32) {
        let marked = self.marked.clone().filter(|own| {
            own.file == file && own.range.contains(line, Some(side.unwrap_or(Side::New)))
        });
        let at = marked.unwrap_or_else(|| Place {
            file: file.into(),
            range: LineRange::line(line, Some(side.unwrap_or(Side::New))),
        });
        // What was written so far goes along.
        self.writes = Some(at);
        self.still = true;
    }

    /// Keeps the comment that is being written. One without words is none.
    pub fn add(&mut self, files: &[FileDiff]) {
        let said = std::mem::take(&mut self.edit).text.trim().to_owned();
        let at = self.writes.take();
        self.still = true;
        let Some(at) = at.filter(|_| !said.is_empty()) else {
            return;
        };
        let file = files.iter().find(|own| own.path() == at.file);
        let quoted = file.map(|file| lines(file, at.range)).unwrap_or_default();
        self.all.push(Note { at, quoted, said });
    }

    pub fn drop_written(&mut self) {
        self.writes = None;
        self.edit = TextEdit::default();
        self.still = true;
    }

    fn remove(&mut self, at: usize) {
        if at < self.all.len() {
            self.all.remove(at);
            self.still = true;
        }
    }

    /// Begins a comment on this passage. What is written on another one is a comment of its own.
    pub fn begin_remark(&mut self, on: Passage) {
        self.add_remark();
        self.on = Some(on);
        self.refused = None;
    }

    /// Keeps the comment on an answer that is being written. One without words is none.
    pub fn add_remark(&mut self) {
        let said = std::mem::take(&mut self.words).text.trim().to_owned();
        let on = self.on.take().filter(|_| !said.is_empty());
        self.remarks.extend(on.map(|on| Remark { on, said }));
    }

    pub fn drop_remark(&mut self) {
        self.on = None;
        self.words = TextEdit::default();
    }

    /// Takes one away by its place among those on answers, or among those on the changes.
    pub fn forget(&mut self, on_answer: bool, at: usize) {
        match on_answer {
            true if at < self.remarks.len() => drop(self.remarks.remove(at)),
            true => {}
            false if at == self.all.len() => self.drop_written(),
            false => self.remove(at),
        }
    }

    /// The session goes aside, where nothing is written or selected.
    pub fn rest(&mut self) {
        self.selected = None;
        self.refused = None;
        self.words.focused = false;
    }

    /// All of them as one message, and none is left. One that is still being written goes along.
    /// `sheet` knows the files by their names in the view.
    pub fn take(&mut self, files: &[FileDiff], sheet: &Sheet) -> Option<String> {
        self.add(files);
        self.add_remark();
        let mut all = std::mem::take(&mut self.all);
        let mut remarks = std::mem::take(&mut self.remarks);
        let about = match (remarks.is_empty(), all.is_empty()) {
            (true, true) => return None,
            (true, false) => "changes",
            (false, true) => "answers",
            (false, false) => "answers and your changes",
        };
        let mut message = format!("My comments on your {about}:");
        // In the order of the session. Those on one answer stay as they were made.
        remarks.sort_by_key(|own| own.on.at);
        for own in &remarks {
            let place = match own.on.marks {
                Marks::Whole(_) => "On your whole answer:",
                Marks::Words(_) => "In your answer:",
            };
            message.push_str(&format!("\n\n{place}\n"));
            quote(&mut message, &own.on.quoted);
            message.push_str(&own.said);
        }
        all.sort_by_key(|own| {
            let file = files.iter().position(|file| file.path() == own.at.file);
            (file, own.at.range.ordered())
        });
        for own in &all {
            message.push_str("\n\n");
            head(&mut message, sheet.path(&own.at.file), own.at.range);
            quote(&mut message, &own.quoted);
            message.push_str(&own.said);
        }
        Some(message)
    }

    /// Changes whenever something else is to be drawn.
    fn version(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        for own in self.all.iter() {
            (&own.at.file, own.at.range, &own.said).hash(&mut hash);
        }
        let writes = self.writes.as_ref();
        writes.map(|own| (&own.file, own.range)).hash(&mut hash);
        if writes.is_some() {
            (&self.edit.text, self.edit.focused).hash(&mut hash);
        }
        self.still.hash(&mut hash);
        hash.finish()
    }
}

/// Puts these lines into `message` so that none of them passes for the person's own.
fn quote(message: &mut String, lines: &[String]) {
    for line in lines {
        message.push_str(&format!("> {line}\n"));
    }
    // Without the empty line the comment is shown as a part of the quote.
    message.push('\n');
}

/// The first of these lines, and that there are more.
fn one_line(lines: &[String]) -> String {
    let more = if lines.len() > 1 { " …" } else { "" };
    let first = lines.iter().find(|line| !line.trim().is_empty());
    let first = first.map_or("", |line| line.trim());
    one_row(&format!("{first}{more}"))
}

/// `lines 3-5`, and that they are gone where the change removed them.
fn numbers(range: LineRange) -> String {
    let lines = match range.ordered() {
        (from, to) if from == to => format!("line {from}"),
        (from, to) => format!("lines {from}-{to}"),
    };
    let removed = match range.anchor_side() {
        Side::Old => " before the change",
        Side::New => "",
    };
    lines + removed
}

/// `src/a.rs, lines 3-5:` in a line of its own. A name can be a whole
/// sentence, which would pass for the person's own. Any with more than a word is quoted.
fn head(message: &mut String, path: &str, range: LineRange) {
    let lines = numbers(range);
    let word = |own: char| own.is_alphanumeric() || own.is_ascii_graphic();
    if path.chars().all(word) {
        return message.push_str(&format!("{path}, {lines}:\n"));
    }
    message.push_str(&format!("In the file with this name, {lines}:\n"));
    quote(message, &[one_row(path)]);
}

/// The lines of `file` in `range`, on the side that the comment is under.
fn lines(file: &FileDiff, range: LineRange) -> Vec<String> {
    let side = range.anchor_side();
    let (from, to) = range.ordered();
    let lines = file.hunks.iter().flat_map(|hunk| &hunk.lines);
    let number = |own: &rune_kit::diff::Line| match side {
        Side::Old => own.old,
        Side::New => own.new,
    };
    let mut found: Vec<String> = lines
        .filter(|own| number(own).is_some_and(|line| (from..=to).contains(&line)))
        .map(|own| own.text.clone())
        .collect();
    if found.len() > QUOTED {
        let left = found.len() - QUOTED;
        found.truncate(QUOTED);
        found.push(format!("[{left} more lines]"));
    }
    found
}

/// Hands the view of the changes what it asks for.
pub struct Beside;

fn files(doc: &DiffDocState) -> &[FileDiff] {
    doc.state.files()
}

impl LineNotes<App> for Beside {
    fn text_selection(
        &self,
        _: &mut App,
        _: &str,
        _: bool,
        _: Option<(&str, LineRange, bool)>,
        _: &mut Tx,
    ) {
    }

    fn version(&self, app: &App, _: &str) -> u64 {
        app.notes.version()
    }

    fn commented(&self, app: &App, file: &str, side: Side, line: u32) -> bool {
        let mut all = app.notes.all.iter();
        all.any(|own| own.at.file == file && own.at.range.contains(line, Some(side)))
    }

    fn annotations(&self, app: &App, p: &Pal, file: &str, side: Side, line: u32) -> Vec<El> {
        let all = app.notes.all.iter().enumerate();
        let mut own: Vec<El> = all
            .filter(|(_, own)| own.at.is_under(file, side, line))
            .map(|(at, own)| saved(p, at, own))
            .collect();
        let writes = app.notes.writes.as_ref();
        if writes.is_some_and(|own| own.is_under(file, side, line)) {
            own.push(written(app, p));
        }
        own
    }

    fn has_annotations(&self, app: &App, _: &Pal, file: &str, side: Side, line: u32) -> bool {
        let all = app.notes.all.iter().map(|own| &own.at);
        let mut all = all.chain(&app.notes.writes);
        all.any(|own| own.is_under(file, side, line))
    }

    fn handoff(&self, app: &mut App, file: &str, what: Handoff, _: &mut Tx) {
        let range = match what {
            Handoff::Selected(range) | Handoff::Ended(range) => range,
            Handoff::Unselected(_) => None,
        };
        app.notes.marked = range.map(|range| Place {
            file: file.into(),
            range,
        });
    }

    fn plus(&self, app: &mut App, file: &str, side: Option<Side>, line: u32, tx: &mut Tx) {
        app.notes.begin(file, side, line);
        app.notes.edit.focused = true;
        app.edit.focused = false;
        tx.focus_when_shown(NOTE, false);
        tx.instant();
    }

    fn plus_quiet(&self, app: &App) -> bool {
        app.notes.still
    }

    fn pointer_moved(&self, app: &mut App, _: &mut Tx) {
        app.notes.still = false;
    }

    fn pose_quiet(&self, app: &App, _: &str) -> bool {
        app.notes.all.is_empty() && app.notes.writes.is_none() && app.notes.marked.is_none()
    }
}

fn saved(p: &Pal, at: usize, own: &Note) -> El {
    let remove = button("Remove", ButtonVariant::Ghost)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.notes.remove(at);
            app.back_to_lines(tx);
            tx.instant();
        })
        .build(&kit(p))
        .key(format!("note-remove-{at}"));
    row()
        .key(format!("note-{at}"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(own.said.clone())
                .font(style::UI)
                .color(p.text)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(remove)
}

fn written(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let field = style::field(&app.notes.edit, style::UI)
        .key(NOTE)
        .label("Your comment on these lines")
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .py(8.0)
        .radius(6.0)
        .fill(p.bg_base)
        .border(1.0, p.border)
        .wrap_anywhere()
        .color(p.text)
        .placeholder("what should be different here", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.notes.edit)
        .on_escape(App::drop_note)
        .on_submit(App::add_note);
    let add = button("Add the comment", ButtonVariant::Contrast)
        .on_press(App::add_note)
        .build(k)
        .key("note-add");
    let leave = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::drop_note)
        .build(k)
        .key("note-cancel");
    let buttons = row().w_full().gap(8.0).child(spacer());
    col()
        .key("note-box")
        .w_full()
        .gap(8.0)
        .child(field)
        .child(buttons.child(leave).child(add))
}

impl App {
    pub fn add_note(&mut self, tx: &mut Tx) {
        self.notes.add(files(&self.changes_shown));
        self.back_to_lines(tx);
        tx.instant();
    }

    pub fn drop_note(&mut self, tx: &mut Tx) {
        self.notes.drop_written();
        self.back_to_lines(tx);
        tx.instant();
    }

    /// Whether the keys belong into the box of a comment on a line: they wrote in it last, and it is in
    /// sight. Else the keys would wait for it, and be nowhere.
    pub fn goes_on_with_note(&self) -> bool {
        let shown = &self.changes_shown.state;
        let writes = self.notes.writes.as_ref();
        let row = writes.and_then(|own| {
            let mut files = shown.files().iter();
            let file = files.position(|file| file.path() == own.file)?;
            shown.row_of_line(file, own.range.anchor_side(), own.range.anchor_line())
        });
        let seen = row.is_some_and(|row| shown.visible_rows().contains(&row));
        seen && self.shows_changes() && self.notes.on_line
    }

    pub fn write_note(&mut self, tx: &mut Tx) {
        self.edit.focused = false;
        self.filter.focused = false;
        self.notes.edit.focused = true;
        tx.focus_when_shown(NOTE, false);
    }

    /// Whether someone is writing a comment.
    pub fn comments(&self) -> bool {
        self.shows_changes() && self.notes.writes.is_some() && self.notes.edit.focused
            || self.has_remark() && self.notes.words.focused
    }

    /// The box or button that a key was pressed in goes away.
    fn back_to_lines(&mut self, tx: &mut Tx) {
        if tx.by_keys() {
            self.enter_changes(tx);
        }
    }

    /// Lines of the changes were marked by key.
    pub fn mark_lines(&mut self, range: Option<rune_kit::diff::LineRange>, tx: &mut Tx) {
        // Without any, no file is asked for.
        let file = range.map_or(0, |own| own.file);
        if let Some(file) = files(&self.changes_shown)
            .get(file)
            .map(|own| own.path().to_owned())
        {
            Beside.handoff(self, &file, Handoff::Ended(range.map(diff_range)), tx);
        }
    }

    /// Begins a comment on them, as the button beside a line does.
    pub fn comment(&mut self, range: rune_kit::diff::LineRange, tx: &mut Tx) {
        let file = files(&self.changes_shown).get(range.file);
        if let Some(file) = file.map(|own| own.path().to_owned()) {
            Beside.plus(self, &file, Some(range.start.side), range.start.line, tx);
        }
    }

    /// The comments as one message, which leaves none.
    pub fn take_notes(&mut self) -> Option<String> {
        let files = files(&self.changes_shown);
        let none = Sheet::default();
        let sheet = self.talk.as_ref().map_or(&none, |talk| &talk.review.sheet);
        self.notes.take(files, sheet)
    }
}
