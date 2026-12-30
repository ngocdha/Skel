use rune::Key;

use crate::app::Dialog;
use crate::app::Tab;
use crate::app::tests::*;
use crate::prefs::Look;

#[test]
fn every_page_can_be_read_out_and_used_by_key() {
    for size in [(1100.0, 760.0), (420.0, 500.0)] {
        for tab in Tab::ALL {
            let mut w = Window::opened(size, session());
            w.rt.update(move |app, tx| app.open_settings(tab, tx));
            w.waits(0.3);
            let found = w.rt.a11y_audit();
            assert!(found.is_empty(), "{size:?} {}: {found:#?}", tab.name());
            assert!(w.has("settings-close"));
            w.key(Key::Escape);
            w.waits(0.3);
            assert!(w.rt.state.dialog.is_none() && w.rt.state.edit.focused);
        }
    }
}

#[test]
fn a_choice_counts_at_once() {
    let mut w = Window::opened((1100.0, 760.0), session());
    // The key that opens them closes them.
    w.chord(',', false);
    w.waits(0.3);
    assert_eq!(w.rt.state.dialog, Some(Dialog::Settings));
    w.click("set-look/segment2");
    assert_eq!(w.rt.state.prefs.look, Look::Dark);
    w.click("set-steps/segment1");
    assert!(w.rt.state.unfolded && w.rt.state.prefs.steps);
    w.click("set-larger");
    assert_eq!(w.rt.state.prefs.zoom, 110);
    w.click("set-normal");
    assert_eq!(w.rt.state.prefs.zoom, 100);
    w.click("set-minimal/segment1");
    assert!(w.rt.state.prefs.minimal);
    // The rest of the page is further down.
    w.rt.wheel(620.0, 400.0, -900.0);
    w.waits(0.3);
    w.click("set-apart/segment1");
    assert!(w.rt.state.prefs.apart && w.rt.state.form.apart);
    w.click("set-wrap/segment1");
    assert!(w.rt.state.prefs.wrap);
    w.click("set-spelling/segment1");
    assert!(w.rt.state.prefs.spelling);
    w.click("settings-Providers");
    assert_eq!(w.rt.state.tab, Tab::Providers);
    w.chord(',', false);
    w.waits(0.3);
    assert!(w.rt.state.dialog.is_none() && w.told().is_empty());
}

#[test]
fn a_question_under_the_settings_takes_no_key() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.chord(',', false);
    w.waits(1.0);
    w.key(Key::Text("1".into()));
    w.key(Key::Enter);
    w.key(Key::Escape);
    assert_eq!(w.told(), []);
}
