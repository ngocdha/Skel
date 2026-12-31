//! The files of the session's folder, as a tree on the right side.

use opencode_ui::palette::Pal;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY as WORDS;
use rune::Color;
use rune::El;
use rune::Tx;
use rune::col;
use rune::icon;
use rune::row;
use rune::text;
use rune_theme_opencode::file_icons;
use rune_theme_opencode::icons;
use skel_events::one_row;

use crate::app::App;
use crate::app::TREE;
use crate::tree::ROWS;
use crate::tree::Row;
use crate::tree::row_key;

pub const ABOUT: &str = "Files in the session's folder, without those that Git ignores";
/// How far each folder is moved in, and how high a row is.
const STEP: f32 = 14.0;
const HIGH: f32 = 26.0;

/// What is in the tab, which `own` is around.
pub fn body(app: &App, p: &Pal, own: El) -> El {
    let own = own.label("Files in the session's folder");
    let Some((tree, rows)) = app.tree_rows() else {
        return own;
    };
    if rows.is_empty() {
        let said = match app.knows_files() {
            true => "This folder has no files.",
            false => "Loading files",
        };
        let words = text(said).key("tree-none").role("status").font(WORDS);
        return own.center().px(24.0).child(words.color(p.muted));
    }
    let marked = tree.marked(&rows);
    let more = (rows.len() >= ROWS).then(|| {
        let words = format!("Only the first {ROWS} rows are shown. Close a folder to see more.");
        let words = text(words).key("tree-more").font(style::UI_SMALL);
        words.color(p.muted).px(8.0).py(6.0)
    });
    let all = rows.iter().enumerate();
    let all = all.map(|(at, own)| one(p, at, own, at == marked));
    let list = col().w_full().padding(6.0).children(all).children(more);
    let port = col()
        .role("tree")
        .label("Files")
        .w_full()
        .h_full()
        .min_h(0.0);
    own.active_descendant(row_key(marked))
        .child(scroller(TREE).build::<App>(p, port, list))
}

fn one(p: &Pal, at: usize, own: &Row, marked: bool) -> El {
    let name = one_row(own.name());
    let path = own.path.clone();
    let glyph = match own.open {
        Some(true) => &icons::CHEVRON_DOWN,
        Some(false) => &icons::CHEVRON_RIGHT,
        None => file_icons::file(&name),
    };
    let glyph = icon(glyph, 14.0).a11y_hidden();
    // The icons of files have colours of their own.
    let glyph = match own.open {
        Some(_) => glyph.color(p.icon_muted),
        None => glyph,
    };
    let ink = if own.open.is_some() { p.text } else { p.muted };
    let line = row()
        .key(row_key(at))
        .role("treeitem")
        .label(name.clone())
        .a11y_selected(marked)
        .w_full()
        .h(HIGH)
        .pl(8.0 + own.deep as f32 * STEP)
        .pr(8.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        // The tab has the keys for all of them.
        .focusable(false)
        .fill(if marked {
            p.pressed
        } else {
            Color::TRANSPARENT
        })
        .hover(p.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| app.take_row(&path, tx))
        .child(glyph)
        .child(text(name).font(style::UI).color(ink).truncate());
    match own.open {
        Some(open) => line.expanded(open),
        None => line,
    }
}
