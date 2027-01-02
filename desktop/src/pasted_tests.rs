//! Unit tests for desktop pasted PNG/JPEG image staging and long-text chip folding (`pasted.rs`).

use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;

use rune::Key;
use skel_events::Request;

use super::*;
use crate::app::tests::Window;
use crate::app::tests::session;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest of it";

fn window(images: bool, folder: Option<PathBuf>) -> Window {
    let session = Session {
        images: Some(images),
        pictures: folder,
        ..session()
    };
    Window::opened((1100.0, 760.0), session)
}

fn paste(own: &mut Window, text: &str, html: Option<&str>) {
    let mut content = ClipboardContent::new(text);
    if let Some(html) = html {
        content = content.with_html(html);
    }
    own.rt.paste_content(content);
    own.waits(0.05);
}

#[test]
fn a_long_paste_is_folded_and_sent_whole() {
    let mut own = window(true, None);
    let long: String = (1..=30).map(|at| format!("line {at}\n")).collect();
    own.types("Why?");
    paste(&mut own, &long, None);
    assert_eq!(own.written(), "Why?");
    assert!(own.has("chip-1"));
    own.key(Key::Enter);
    let whole = format!("Why?\n\n{}", long.trim());
    assert_eq!(own.told(), [Request::Say(whole.clone())]);
    assert!(!own.has("chip-1") && own.written().is_empty());
    // A few lines go into the box, and end as they do here.
    paste(&mut own, "a\r\nb", None);
    assert!(own.rt.state.pasted.is_empty());
    assert_eq!(own.written(), "a\nb");
}

#[test]
fn a_chip_can_be_changed_put_into_the_box_and_removed() {
    let mut own = window(true, None);
    let long = "x ".repeat(LONG);
    paste(&mut own, &long, None);
    paste(&mut own, &long, None);
    own.click("chip-1");
    assert_eq!(own.rt.state.dialog, Some(Dialog::Pasted(1)));
    own.rt
        .update(|app, _| app.pasted.edit = TextEdit::new("short"));
    own.click("chip-save");
    assert_eq!(
        own.rt.state.pasted.chips()[0].holds,
        Holds::Text("short".into())
    );
    own.click("chip-drop-2");
    assert_eq!(own.rt.state.pasted.chips().len(), 1);
    own.click("chip-1");
    own.click("chip-insert");
    assert_eq!(
        (own.written(), own.rt.state.pasted.is_empty()),
        ("short", true)
    );
}

#[test]
fn rich_text_keeps_its_links() {
    let mut own = window(true, None);
    let html = r#"See <a href="https://a.b/c">the docs</a>"#;
    paste(&mut own, "See the docs", Some(html));
    assert_eq!(own.written(), "See [the docs](https://a.b/c)");
}

#[test]
fn a_picture_is_a_private_file_that_the_message_names() {
    let own = tempfile::tempdir().unwrap();
    let folder = own.path().join("out/t");
    let mut window = window(true, Some(folder.clone()));
    window.rt.update(|app, tx| app.paste_picture(PNG, tx));
    window
        .rt
        .update(|app, tx| app.paste_picture(b"\xff\xd8\xffjpeg", tx));
    let file = folder.join("pasted-1.png");
    assert_eq!(std::fs::read(&file).unwrap(), PNG);
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&folder), mode(&file)), (0o700, 0o600));
    window.waits(0.1);
    window.types("What is it?");
    window.key(Key::Enter);
    let sent = format!(
        "What is it?\n\nLook at this image: {}\n\nLook at this image: {}",
        file.display(),
        folder.join("pasted-1.jpg").display()
    );
    assert_eq!(window.told(), [Request::Say(sent)]);
    // One that is taken out is gone, and one that was sent stays for the model.
    window.rt.update(|app, tx| app.paste_picture(PNG, tx));
    assert!(folder.join("pasted-2.png").exists());
    let last = window.rt.state.pasted.chips()[0].number;
    window.rt.update(move |app, tx| app.drop_chip(last, tx));
    assert!(!folder.join("pasted-2.png").exists() && file.exists());
}

#[test]
fn nothing_is_written_over_and_no_link_is_followed() {
    let own = tempfile::tempdir().unwrap();
    let victim = own.path().join("victim");
    std::fs::write(own.path().join("pasted-1.png"), "mine").unwrap();
    symlink(&victim, own.path().join("pasted-2.png")).unwrap();
    let file = keep(own.path(), PNG, "png").unwrap();
    assert_eq!(file, own.path().join("pasted-3.png"));
    assert!(!victim.exists());
    let link = own.path().join("link");
    symlink(own.path(), &link).unwrap();
    assert!(keep(&link, PNG, "png").is_err());
}

#[test]
fn what_cannot_be_a_picture_says_why() {
    let own = tempfile::tempdir().unwrap();
    let folder = Some(own.path().join("t"));
    let why = |window: &mut Window, bytes: Vec<u8>| {
        window
            .rt
            .update(move |app, tx| app.paste_picture(&bytes, tx));
        window.waits(0.05);
        assert!(window.has("paste-refused") && window.rt.state.pasted.is_empty());
        window.rt.state.pasted.refused.clone().unwrap()
    };
    let mut fits = window(true, folder.clone());
    assert!(why(&mut fits, b"GIF89a".to_vec()).contains("PNG and JPEG"));
    let mut large = PNG.to_vec();
    large.resize(LARGEST + 1, 0);
    assert!(why(&mut fits, large).contains("limit is 10 MB"));
    let mut blind = window(false, folder);
    assert!(why(&mut blind, PNG.to_vec()).contains("doesn't accept images"));
    let mut shut = window(true, None);
    assert!(why(&mut shut, PNG.to_vec()).contains("can't read"));
    assert!(!own.path().join("t").exists());
}

#[test]
fn a_draft_has_the_text_and_not_the_pictures() {
    let own = tempfile::tempdir().unwrap();
    let mut window = window(true, Some(own.path().join("t")));
    window.types("a");
    window.rt.update(|app, tx| app.paste_picture(PNG, tx));
    paste(&mut window, &"b\n".repeat(20), None);
    window.rt.update(|app, _| app.unfold_pasted());
    assert_eq!(
        window.written(),
        format!("a\n\n{}", "b\n".repeat(20).trim())
    );
    assert_eq!(std::fs::read_dir(own.path().join("t")).unwrap().count(), 0);
}
