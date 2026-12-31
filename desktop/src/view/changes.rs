//! The changes of the session, as the right side of the window shows them: which of them, a list of the
//! files with what the person has seen, their lines, and what can be done with all of it.

use std::rc::Rc;

use opencode_code_view::diff::DiffViewer;
use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::popup::MenuButton as _;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::BODY_MED;
use opencode_ui::widgets::DialogKind;
use opencode_ui::widgets::DialogSize;
use opencode_ui::widgets::Fit;
use opencode_ui::widgets::button;
use opencode_ui::widgets::dialog_card;
use opencode_ui::widgets::dialog_window;
use opencode_ui::widgets::sized_modal;
use opencode_ui::widgets::status_row;
use rune::Color;
use rune::Cx;
use rune::El;
use rune::GrowthSpec;
use rune::Tx;
use rune::col;
use rune::icon;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::SegmentedControl;
use rune_kit::TextInput;
use rune_kit::diff::DiffMode;
use rune_kit::diff::FileStatus;
use rune_theme_opencode::icons;
use skel_events::one_row;
use skel_events::printable;
use skel_events::window::Brought;

use super::folder;
use super::parts;
use crate::app::App;
use crate::app::FILE;
use crate::app::FILES;
use crate::app::LINES;
use crate::app::Review;
use crate::app::Stage;
use crate::app::file_key;
use crate::changes::Entry;
use crate::changes::Scope;
use crate::narrow::Kind;
use crate::notes::Beside;
use crate::talk::Talk;

/// Of so many files the names can be looked through.
const MANY: usize = 6;

/// What is chosen about them, in the top row of the right side.
pub fn tools(app: &App, p: &Pal) -> Vec<El> {
    let split = app.changes_shown.state.mode() == DiffMode::Split;
    let modes = SegmentedControl::new(&["Unified", "Split"], Some(usize::from(split)))
        .label("Lines")
        .fit()
        .on_pick(|app: &mut App, at: usize, tx: &mut Tx| {
            let mode = if at == 1 {
                DiffMode::Split
            } else {
                DiffMode::Unified
            };
            app.changes_shown.set_mode(mode);
            tx.instant();
        })
        .build(&kit(p))
        .key("changes-mode");
    vec![modes]
}

/// The changes, under that row.
pub fn body(app: &App, p: &Pal) -> Vec<El> {
    let Some(talk) = &app.talk else {
        return vec![];
    };
    let review = &talk.review;
    let mut all = vec![head(p, review)];
    all.extend(narrowed(app, p, review));
    all.extend(about(p, talk));
    let empty = review.sheet.entries.is_empty();
    let tall = review.tall(app.height.get());
    all.extend((tall > 0.0).then(|| files(p, review, tall)));
    let said = |own: El| {
        let own = col().grow(1.0).w_full().center().px(24.0).child(own);
        own.key("changes-none")
    };
    all.push(match (empty, review.sheet.scope) {
        (false, _) => lines(app, p, review),
        (_, None) => {
            let words = "Comparing with the start of the session";
            said(status_row(p, "changes-loading", words))
        }
        (_, Some(own)) => {
            let words = match own {
                _ if review.narrow.is_on() => "No file matches the filter.",
                Scope::Began if !review.untold.is_empty() => {
                    "None of these files can be shown as text."
                }
                Scope::Began => "No changes since the session started.",
                Scope::Edits => "Skel hasn't edited anything since you opened this session here.",
            };
            said(text(words).role("status").font(BODY).color(p.muted).wrap())
        }
    });
    all.extend(
        (app.lines_have_keys && !empty)
            .then(|| hint(p, "↑ ↓ line · [ ] file · v viewed · enter comment")),
    );
    all.extend(
        review
            .keyed
            .then(|| hint(p, "↑ ↓ file · v viewed · enter show")),
    );
    all.extend(super::commit::view(app, p, talk));
    all.extend(back(app, p, talk));
    all.extend(comments(app, p));
    all
}

/// Which changes these are, and how many of the files the person has seen.
fn head(p: &Pal, review: &Review) -> El {
    // Where nothing can be compared the edits are there, whatever was chosen.
    let chosen = match review.sheet.scope.unwrap_or(review.scope) {
        Scope::Began => "Since the session started",
        Scope::Edits => "Skel's edits",
    };
    let scope = parts::short_choice(p, "changes-scope", "Show", chosen.into())
        .shrink()
        .min_w(48.0)
        .menu_button("changes-scope", scopes);
    let own = row().key("changes-head").w_full().px(6.0).pb(4.0).gap(8.0);
    let own = own.center_y().child(scope).child(spacer());
    let (seen, count) = review.sheet.progress();
    let narrow = narrow_button(p, review);
    if review.len() == 0 {
        return own.children(review.narrow.is_on().then_some(narrow));
    }
    let own = own.child(narrow);
    let words = format!("{seen} of {count} viewed");
    let small = text(words.clone()).font(style::UI_SMALL).color(p.muted);
    let glyph = match review.folded {
        true => &icons::CHEVRON_RIGHT,
        false => &icons::CHEVRON_DOWN,
    };
    let list = row()
        .key("changes-list")
        .role("button")
        .label(format!("Files, {words}"))
        .help(if review.folded {
            "Show the files"
        } else {
            "Hide the files"
        })
        .expanded(!review.folded)
        .h(28.0)
        .px(6.0)
        .gap(4.0)
        .radius(6.0)
        .center_y()
        .focusable(true)
        .focus_default(p)
        .hover(p.hover)
        .press(p.pressed)
        .on_press(App::fold_files)
        .child(small)
        .child(icon(glyph, 12.0).color(p.icon_faint).a11y_hidden());
    own.child(list)
}

/// Opens to which of the files are shown.
fn narrow_button(p: &Pal, review: &Review) -> El {
    let on = review.narrow.is_on();
    let words = match review.narrow.kind {
        Kind::All if on => "Filtered",
        Kind::All => "Filter",
        Kind::New => "New",
        Kind::Changed => "Changed",
        Kind::Deleted => "Deleted",
    };
    parts::quiet_button(p, "changes-narrow", words.into())
        .label(format!("Which files: {words}"))
        .help("Choose which files to show")
        .fill(if on { p.pressed } else { Color::TRANSPARENT })
        .menu_button("changes-narrow", kinds)
}

fn kinds(app: &mut App, tx: &mut Tx) {
    let Some(talk) = &app.talk else { return };
    let now = talk.review.narrow.clone();
    let mut menu = Menu::new("Which files");
    for (kind, id, words) in Kind::ALL {
        menu = menu.item(Item::new(id, words).radio(now.kind == kind));
    }
    let space = Item::new("space", "Hide white-space changes").checked(now.no_space);
    let menu = menu.group("Lines").item(space);
    popup::open(app, menu, "changes-narrow", tx, |app: &mut App, id, tx| {
        let Some(id) = id else { return };
        let kind = Kind::ALL.iter().find(|own| own.1 == id).map(|own| own.0);
        app.narrow_changes(
            |own| match kind {
                Some(kind) => own.kind = kind,
                None => own.no_space = !own.no_space,
            },
            tx,
        );
    });
}

/// What is looked for in the names, and how many files are not shown.
fn narrowed(app: &App, p: &Pal, review: &Review) -> Option<El> {
    let on = review.narrow.is_on();
    if !on && review.len() < MANY {
        return None;
    }
    let mut field = TextInput::new(&app.past.names)
        .label("Filter the files by name")
        .placeholder("Filter by name")
        .width(None)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.past.names)
        .on_change(App::name_changes);
    if on {
        field = field
            .clear_button()
            .clear_button_label("Show all files")
            .on_action(App::show_all_changes);
    }
    let field = field.build(&kit(p)).key("changes-names").w_full();
    let own = col().w_full().px(12.0).pb(6.0).gap(4.0).child(field);
    let hidden = review.narrowed.as_ref().map(|own| {
        let files = |count: usize| match count {
            1 => "1 file".to_owned(),
            count => format!("{count} files"),
        };
        let mut said = vec![];
        said.extend((own.hidden > 0).then(|| format!("{} not shown", files(own.hidden))));
        said.extend((own.spaces > 0).then(|| {
            let differ = if own.spaces == 1 { "differs" } else { "differ" };
            format!("{} {differ} only in white space", files(own.spaces))
        }));
        said.join(", ")
    });
    let hidden = hidden.filter(|own| !own.is_empty());
    Some(own.children(hidden.map(|own| {
        let own = text(own).key("changes-hidden").role("status");
        own.font(style::UI_SMALL).color(p.muted).wrap().w_full()
    })))
}

fn scopes(app: &mut App, tx: &mut Tx) {
    let Some(talk) = &app.talk else { return };
    let now = talk.review.sheet.scope.unwrap_or(talk.review.scope);
    let began = Item::new("began", "Since the session started").radio(now == Scope::Began);
    let edits = Item::new("edits", "Skel's edits").radio(now == Scope::Edits);
    let menu = Menu::new("Show")
        .item(began.note("one entry per file"))
        .item(edits.note("one entry per edit, in order"));
    popup::open(
        app,
        menu,
        "changes-scope",
        tx,
        |app: &mut App, id, tx| match id {
            Some("began") => app.choose_scope(Scope::Began, tx),
            Some("edits") => app.choose_scope(Scope::Edits, tx),
            _ => {}
        },
    );
}

/// What to know of these changes: why they are not what was asked for, or whose they are too.
fn about(p: &Pal, talk: &Talk) -> Option<El> {
    let compared = talk.compared.as_ref();
    let fault = compared.and_then(|own| own.fault.as_deref());
    let words = match (talk.review.scope, fault) {
        (Scope::Edits, _) => return None,
        (Scope::Began, Some(why)) => {
            format!(
                "{} This shows Skel's edits instead.",
                sentence(&printable(why))
            )
        }
        (Scope::Began, None) => {
            // In a worktree of its own nobody else works.
            let shared = compared.is_some_and(|own| own.apart.is_none()) && talk.review.len() > 0;
            let shared =
                shared.then_some("Includes changes that you or others made in this folder.");
            let others = match talk.review.others {
                0 => None,
                1 => {
                    Some("Skel also edited 1 file that isn't listed here: see Skel's edits.".into())
                }
                own => Some(format!(
                    "Skel also edited {own} files that aren't listed here: see Skel's edits."
                )),
            };
            let all: Vec<String> = shared
                .map(str::to_owned)
                .into_iter()
                .chain(others)
                .collect();
            if all.is_empty() {
                return None;
            }
            all.join(" ")
        }
    };
    let words = text(words).key("changes-about").role("status");
    let words = words.font(style::UI_SMALL).color(p.muted).wrap();
    Some(words.w_full().px(12.0).pb(6.0))
}

/// `words` with a full stop at their end.
fn sentence(words: &str) -> String {
    let words = words.trim();
    match words.ends_with(['.', '!', '?']) {
        true => words.into(),
        false => format!("{words}."),
    }
}

/// The files, each with a box that says whether the person has seen it. There can be hundreds.
fn files(p: &Pal, review: &Review, tall: f32) -> El {
    let own = *p;
    let rows = col()
        .key("changes-file-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            review.len(),
            FILE,
            |app: &App, at| {
                let review = app.talk.as_ref().map(|talk| &talk.review);
                let name = review.and_then(|own| own.name(at));
                file_key(name.unwrap_or_default()).into()
            },
            move |app: &App, at| {
                let review = app.talk.as_ref().map(|talk| &talk.review);
                review.map_or_else(row, |review| file(&own, review, at))
            },
        );
    let port = col().w_full().h(tall);
    let list = scroller("changes-files-port").build::<App>(p, port, rows);
    let list = col()
        .key(FILES)
        .role("listbox")
        .label("Changed files")
        .w_full()
        .px(6.0)
        .pb(6.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .focusable(true)
        .keyboard_focus_only()
        .focus_inset(p)
        .on_key(App::files_key)
        .on_focus_within_change(App::files_have)
        .child(list);
    match review.name(review.marked()).filter(|_| review.keyed) {
        Some(own) => list.active_descendant(file_key(own)),
        None => list,
    }
}

/// The name of a file and the folder that it is in, with what follows its name in the view.
fn parted(name: &str, path: &str) -> (String, String) {
    let cut = path.rfind('/').map_or(0, |at| at + 1);
    let own = name.get(cut..).unwrap_or(name);
    (own.into(), path[..cut].into())
}

fn file(p: &Pal, review: &Review, at: usize) -> El {
    let marked = review.keyed && review.marked() == at;
    let line = |label: String, own: &str| {
        row()
            .key(file_key(own))
            .role("option")
            .a11y_selected(marked)
            .label(label)
            .w_full()
            .h(FILE)
            .pr(6.0)
            .center_y()
            .radius(6.0)
            // The list has the keys, and names the one that they are at.
            .focusable(false)
            .fill(if marked {
                p.pressed
            } else {
                Color::TRANSPARENT
            })
    };
    let named = |name: String, folder: String, ink: Color| {
        let name = text(name).font(style::UI).color(ink).truncate();
        let folder = text(folder).font(style::UI_SMALL).color(p.muted);
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(6.0)
            .center_y()
            .child(name.shrink().min_w(0.0))
            // It goes before anything of the name does.
            .child(
                row()
                    .grow(1.0)
                    .flex_basis(0.0)
                    .min_w(0.0)
                    .child(folder.truncate()),
            )
    };
    let small = |words: String, ink: Color| text(words).font(style::UI_SMALL).color(ink);
    let Some(own) = review.sheet.entries.get(at) else {
        let name = review.name(at).unwrap_or_default();
        let (file, folder) = parted(name, name);
        let why = "not text, or too large";
        return line(format!("{name}, {why}"), name)
            .pl(28.0)
            .gap(8.0)
            .child(named(file, folder, p.muted))
            .child(small(why.into(), p.muted));
    };
    let (word, sign, ink) = match own.status {
        FileStatus::Added => ("new", "A", p.success),
        FileStatus::Deleted => ("deleted", "D", p.danger),
        FileStatus::Renamed => ("moved", "M", p.info),
        _ => ("changed", "M", p.info),
    };
    let seen = match (own.at, own.seen) {
        (None, _) => ", earlier version",
        (_, true) => ", viewed",
        (_, false) => "",
    };
    let (added, removed) = (own.added, own.removed);
    let name = own.name.clone();
    let kind = own.kind.map(|kind| format!(", {kind}")).unwrap_or_default();
    let label = format!("{name}, {word}{kind}, {added} added, {removed} removed{seen}");
    let (file, folder) = parted(&own.name, &own.path);
    let ink_of_name = if own.seen { p.muted } else { p.text };
    let shows = name.clone();
    line(label, &name).child(tick(p, own)).child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h_full()
            .gap(8.0)
            .center_y()
            .radius(6.0)
            .hover(p.hover)
            .a11y_hidden()
            .on_press(move |app: &mut App, tx: &mut Tx| app.show_file(&shows, false, tx))
            .child(small(sign.into(), ink).w(12.0))
            .child(named(file, folder, ink_of_name))
            .children(own.kind.map(|kind| small(kind.into(), p.warning)))
            .child(small(format!("+{added}"), p.success))
            .child(small(format!("-{removed}"), p.danger).pr(4.0)),
    )
}

/// The box that says whether a file was seen.
fn tick(p: &Pal, own: &Entry) -> El {
    let room = row().size(FILE, FILE).center().a11y_hidden();
    if own.at.is_none() {
        return room;
    }
    let mark = text(if own.seen { "✓" } else { " " }).font(style::UI_SMALL);
    let square = row()
        .size(15.0, 15.0)
        .center()
        .radius(4.0)
        .fill(if own.seen { p.accent } else { p.bg_base })
        .border(1.0, if own.seen { p.accent } else { p.muted })
        .child(mark.color(p.on_fill));
    let name = own.name.clone();
    let key = format!("seen-{}", file_key(&name));
    room.key(key)
        .radius(6.0)
        .hover(p.hover)
        .help(if own.seen {
            "Mark as not viewed"
        } else {
            "Mark as viewed"
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.see(&name, tx);
        })
        .child(square)
}

/// The changed lines, in the place that the keys are in for all of them.
fn lines(app: &App, p: &Pal, review: &Review) -> El {
    let view = DiffViewer::new(
        "changes-view",
        |app: &App| &app.changes_shown,
        |app: &mut App| &mut app.changes_shown,
    );
    let view = view.overview(false).notes(Rc::new(Beside)).build(app, p);
    let shown = &app.changes_shown.state;
    // It learns which rows are on the screen when those are others, and knows none of its new files. With
    // half of the room they are, and with all of it once more: both are over before anything is drawn.
    let blind = review.blind && shown.visible_rows().is_empty();
    let own = col()
        .key(LINES)
        .role("document")
        .label("Changed lines")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .focusable(true)
        .keyboard_focus_only()
        .focus_inset(p)
        .on_key(App::changes_key)
        .on_focus_within_change(App::lines_have)
        .child(view)
        .children(blind.then(|| col().key("changes-blind").grow(1.0)));
    match shown.cursor_key() {
        Some(line) => own.active_descendant(line),
        None => own,
    }
}

/// What the keys do where they are.
fn hint(p: &Pal, words: &'static str) -> El {
    let words = text(words).font(style::UI_SMALL).color(p.muted).truncate();
    row()
        .key("changes-hint")
        .w_full()
        .px(12.0)
        .py(6.0)
        .child(words)
}

/// The way of the work into the person's checkout, for a session that has a worktree of its own.
fn back(app: &App, p: &Pal, talk: &Talk) -> Option<El> {
    let about = app.about();
    let brought = talk.brought.as_ref();
    if about.is_none() && brought.is_none() && !talk.review.brings {
        return None;
    }
    let small = |words: String, ink: Color| text(words).font(style::UI_SMALL).color(ink);
    let said = |words: String, ink: Color| {
        let words = small(words, ink).key("bring-said").role("status");
        words.wrap().w_full()
    };
    let brings = talk.review.brings;
    let mut own = col()
        .key("bring-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    if let Some(done) = brought {
        let ink = match done {
            Brought::Done { .. } => p.success,
            Brought::Refused { .. } => p.danger,
        };
        own = own.child(said(app.brought_words(done), ink));
    }
    let Some(about) = about else {
        // It ended while that was under way.
        let words = "The session ended before it said whether the changes were applied. Check \
                     your checkout.";
        let ended = brings.then(|| said(words.into(), p.warning));
        return Some(own.children(ended));
    };
    let blocked = about.apart.blocked.as_deref();
    // It can also be that all of it is there already, which is no warning.
    if let Some(why) = blocked.filter(|_| !brings) {
        own = own.child(
            small(sentence(&printable(why)), p.text)
                .key("bring-blocked")
                .wrap()
                .w_full(),
        );
    }
    let into = match &about.apart.branch {
        Some(branch) => format!("{} · {}", folder(app, &about.apart.into), one_row(branch)),
        None => folder(app, &about.apart.into),
    };
    let words = match brings {
        true => "Applying",
        false if !talk.review.shows_all() => "Show all changes to apply",
        false => "Apply to my checkout",
    };
    let bring = button(words, ButtonVariant::Neutral)
        .disabled(brings || blocked.is_some())
        .on_press(App::ask_bring_back)
        .build(&kit(p))
        .key("bring");
    let bring = match blocked {
        Some(why) => bring.description(printable(why)),
        None => bring,
    };
    let place = small(into, p.muted).truncate().shrink().min_w(0.0);
    let last = row().w_full().gap(8.0).center_y().child(place);
    Some(own.child(last.child(spacer()).child(bring)))
}

/// The question before that. What it is about can change while it is open.
pub fn bring_back(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let asked = app
        .talk
        .as_ref()
        .and_then(|talk| talk.review.asked.as_ref());
    let Some(asked) = asked else { return vec![] };
    let k = &kit(p);
    let title = "Apply these changes to your checkout?";
    let files = |count: usize| match count {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let mut words = col().w_full().padding(16.0).gap(6.0);
    words = words.child(text(title).font(BODY_MED).color(p.text));
    if asked.changed {
        let now = "The changes are different now. This is what would be applied.";
        let now = text(now).key("bring-changed").role("status").font(BODY);
        words = words.child(now.color(p.warning).wrap().w_full());
    }
    let (what, yes) = match &asked.about {
        None => ("There is nothing left to apply.".to_owned(), None),
        Some(own) => {
            let into = folder(app, &own.apart.into);
            let at = match &own.apart.branch {
                Some(branch) => format!("which has {} checked out", one_row(branch)),
                None => "which has no branch checked out".into(),
            };
            // Of the whole worktree, which can be more than the list has, less what is there already.
            let count = files(own.apart.files);
            let what = format!(
                "{count} will change in {into}, {at}. Nothing is committed: you can review the \
                 changes first."
            );
            let digest = own.apart.digest.clone();
            let yes = own.apart.blocked.is_none().then(|| {
                button("Apply changes", ButtonVariant::Contrast)
                    .on_press(move |app: &mut App, tx: &mut Tx| app.bring_back(&digest, tx))
                    .build(k)
                    .key("bring-yes")
                    // It takes no press yet.
                    .opacity(if app.bring_back_counts() { 1.0 } else { 0.5 })
            });
            (what, yes)
        }
    };
    words = words.child(
        text(what)
            .key("bring-what")
            .font(BODY)
            .color(p.muted)
            .wrap_anywhere()
            .w_full(),
    );
    let blocked = asked.about.as_ref();
    let blocked = blocked.and_then(|own| own.apart.blocked.as_deref());
    words = words.children(blocked.map(|why| {
        let why = text(sentence(&printable(why))).font(BODY).color(p.warning);
        why.wrap().w_full()
    }));
    let no = button("Not now", ButtonVariant::Ghost)
        .on_press(App::leave_bring_back)
        .build(k)
        .key("bring-not")
        .autofocus();
    let card = dialog_card(p, DialogKind::Form)
        .key("bring-back")
        .role("alertdialog")
        .label(title)
        .described_by("bring-what")
        .modal_tx(false, App::leave_bring_back)
        .child(words)
        .child(
            row()
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .child(spacer())
                .child(no)
                .children(yes),
        );
    let window = dialog_window(cx, 1.0);
    sized_modal(
        "bring-back",
        p,
        DialogSize::Normal,
        Fit::Content,
        window,
        card,
    )
}

/// What becomes of the comments on the changes, while there are any. Those on answers go along.
fn comments(app: &App, p: &Pal) -> Option<El> {
    let any = app.notes.len() > 0 || app.notes.writes.is_some();
    if !any || app.stage != Stage::Live {
        return None;
    }
    let send = super::answers::send(app, p, "notes-send");
    let bar = row().key("notes-bar").w_full().px(12.0).py(8.0).center_y();
    let bar = bar.border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    Some(bar.child(spacer()).child(send))
}
