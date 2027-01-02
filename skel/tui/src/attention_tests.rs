//! Unit tests for terminal window titles, focus-aware notifications, and alert debouncing (`attention.rs`).

use super::*;

use std::time::Duration;
use std::time::Instant;

use skel_events::Alerts;

const ALL: Alerts = Alerts {
    asked: true,
    ended: true,
    always: false,
    way: None,
    silent: false,
};
const SECOND: Duration = Duration::from_secs(1);

fn away(alerts: Alerts) -> Watch {
    let mut watch = Watch::new(alerts);
    watch.focused = Some(false);
    watch
}

#[test]
fn each_state_has_a_title_of_its_own() {
    use Attention::*;
    let titles = |ascii| [Idle, Working, Asked, Done, Failed].map(|at| at.title("Skel", ascii));
    assert_eq!(
        titles(false),
        [
            "╱ skel · Skel",
            "○ working · Skel",
            "▲ needs you · Skel",
            "✓ done · Skel",
            "✗ failed · Skel"
        ]
    );
    assert_eq!(
        titles(true),
        [
            "/ skel - Skel",
            "* working - Skel",
            "! needs you - Skel",
            "+ done - Skel",
            "x failed - Skel"
        ]
    );
    assert_eq!(Idle.title("dự\x07án", true), "/ skel - d?\\u{7}?n");
    assert_eq!(Idle.title("a\x1b]0;b", false), "╱ skel · a\\u{1b}]0;b");
    assert!(Asked.title(&"日".repeat(85), false).len() < 256);
}

#[test]
fn an_alert_waits_and_comes_once() {
    let now = Instant::now();
    for (state, alert) in [
        (Attention::Asked, Alert::Asked),
        (Attention::Done, Alert::Finished),
        (Attention::Failed, Alert::Failed),
    ] {
        let mut watch = away(ALL);
        watch.at(Attention::Working, None, now);
        assert_eq!(watch.wait(now), None);
        watch.at(state, None, now);
        assert_eq!(watch.wait(now), Some(SECOND));
        assert_eq!(watch.due(now + SECOND / 2), None);
        // The same state again is nothing new.
        watch.at(state, None, now + SECOND / 2);
        assert_eq!(watch.due(now + SECOND), Some(alert));
        assert_eq!(watch.due(now + SECOND * 2), None);
        assert_eq!(watch.wait(now), None);
    }
}

#[test]
fn what_is_over_within_the_second_is_not_told() {
    let now = Instant::now();
    let mut watch = away(ALL);
    watch.at(Attention::Done, None, now);
    watch.at(Attention::Working, None, now + SECOND / 2);
    assert_eq!(watch.due(now + SECOND * 5), None);
    // The next one waits for its own second.
    watch.at(Attention::Done, None, now + SECOND * 6);
    assert_eq!(watch.due(now + SECOND * 6), None);
    assert_eq!(watch.due(now + SECOND * 7), Some(Alert::Finished));
}

#[test]
fn only_a_window_known_to_be_out_of_focus_alerts() {
    let now = Instant::now();
    for (focused, always, told) in [
        (None, false, false),
        (Some(true), false, false),
        (Some(false), false, true),
        (None, true, true),
        (Some(true), true, true),
    ] {
        let mut watch = Watch::new(Alerts { always, ..ALL });
        watch.at(Attention::Done, None, now);
        // What counts is the focus as the second is over.
        watch.focused = focused;
        let due = watch.due(now + SECOND);
        assert_eq!(due.is_some(), told, "{focused:?} {always}");
        // Leaving later is no reason to tell of what was seen.
        watch.focused = Some(false);
        assert_eq!(watch.due(now + SECOND * 2), None);
    }
}

#[test]
fn each_kind_can_be_left_out() {
    let now = Instant::now();
    let told = |alerts, state| {
        let mut watch = away(alerts);
        watch.at(state, None, now);
        watch.due(now + SECOND).is_some()
    };
    let asked = Alerts {
        ended: false,
        ..ALL
    };
    let ended = Alerts {
        asked: false,
        ..ALL
    };
    assert!(told(asked, Attention::Asked) && !told(asked, Attention::Failed));
    assert!(told(ended, Attention::Done) && !told(ended, Attention::Asked));
    assert!(!told(Alerts::default(), Attention::Asked));
}

#[test]
fn a_notification_is_one_short_row() {
    assert_eq!(
        sequence(Alert::Asked, "a;b\x07\n", Way::Osc777, false),
        "\x1b]777;notify;Skel;Skel needs your approval in a,b\\u{7} \x07"
    );
    assert_eq!(
        sequence(Alert::Finished, "Skel", Way::Osc9, false),
        "\x1b]9;Skel is done in Skel\x07"
    );
    assert_eq!(sequence(Alert::Failed, "Skel", Way::Bell, false), "\x07");
    let long = sequence(Alert::Finished, &"日".repeat(200), Way::Osc9, false);
    assert!(long.ends_with("…\x07"));
    assert!(long.len() <= "\x1b]9;\x07".len() + BODY);
    assert_eq!(
        sequence(Alert::Finished, "Skel", Way::Osc9, true),
        "\x1bPtmux;\x1b\x1b]9;Skel is done in Skel\x07\x1b\\"
    );
    assert_eq!(sequence(Alert::Finished, "Skel", Way::Bell, true), "\x07");
}

#[test]
fn a_notification_goes_where_one_is_shown() {
    let of = |vars: &[(&str, &str)]| {
        way(|name| {
            let found = vars.iter().find(|(own, _)| *own == name);
            found.map(|(_, value)| value.to_string())
        })
    };
    for vars in [
        &[("TERM_PROGRAM", "ghostty"), ("TERM", "xterm-ghostty")][..],
        &[("TERM_PROGRAM", "iTerm.app")],
        &[("TERM_PROGRAM", "WezTerm"), ("TERM", "xterm-256color")],
        &[("TERM_PROGRAM", "WarpTerminal")],
        &[("TERM", "xterm-kitty")],
        &[("TERM", "xterm-kitty"), ("TERM_PROGRAM", "vscode")],
        &[("TERM", "xterm-256color"), ("KITTY_WINDOW_ID", "1")],
    ] {
        assert_eq!(of(vars), Way::Osc9, "{vars:?}");
    }
    for vars in [
        &[][..],
        &[("TERM", "xterm-256color")],
        &[("TERM_PROGRAM", "Apple_Terminal")],
        &[("TERM_PROGRAM", "vscode"), ("TERM", "xterm-256color")],
        &[("TERM_PROGRAM", "vscode"), ("KITTY_WINDOW_ID", "1")],
        &[("TERM_PROGRAM", "ghostty"), ("TERM", "alacritty")],
        &[("TERM_PROGRAM", "tmux"), ("TERM", "tmux-256color")],
        &[("TMUX", "/tmp/x,1,0"), ("TERM_PROGRAM", "ghostty")],
        &[("STY", "1.pts"), ("TERM", "xterm-kitty")],
        &[("ZELLIJ", "0"), ("TERM", "xterm-kitty")],
    ] {
        assert_eq!(of(vars), Way::Bell, "{vars:?}");
    }
}

#[test]
fn each_card_calls_once() {
    let now = Instant::now();
    let mut watch = away(ALL);
    watch.at(Attention::Asked, Some(1), now);
    assert_eq!(watch.due(now + SECOND), Some(Alert::Asked));
    // The person answers the first and leaves before they saw the one behind it.
    watch.at(Attention::Asked, Some(2), now + SECOND * 5);
    assert_eq!(watch.due(now + SECOND * 5), None);
    assert_eq!(watch.due(now + SECOND * 6), Some(Alert::Asked));
}

#[test]
fn how_a_turn_ended_is_told_once_whatever_waits_beside_it() {
    let now = Instant::now();
    let mut watch = away(ALL);
    watch.at(Attention::Done, None, now);
    assert_eq!(watch.due(now + SECOND), Some(Alert::Finished));
    // A question about an extension comes to the front, and goes again.
    for (seconds, card) in [(2, Some(1 << 63)), (4, None)] {
        watch.at(Attention::Done, card, now + SECOND * seconds);
        assert_eq!(watch.due(now + SECOND * (seconds + 1)), None);
    }
}

#[test]
fn only_gnu_screen_garbles_a_title() {
    let of = |vars: &[(&str, &str)]| {
        garbles(|name| {
            let found = vars.iter().find(|(own, _)| *own == name);
            found.map(|(_, value)| value.to_string())
        })
    };
    assert!(of(&[("STY", "1.pts"), ("TERM", "xterm")]));
    assert!(of(&[("TERM", "screen.xterm-256color")]));
    assert!(!of(&[("TMUX", "/x,1,0"), ("TERM", "screen")]));
    assert!(!of(&[("STY", ""), ("TERM", "xterm")]));
}

#[test]
fn only_a_terminal_known_to_open_links_gets_them() {
    let of = |vars: &[(&str, &str)]| {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect();
        links(move |name| {
            let found = vars.iter().find(|(own, _)| own == name);
            found.map(|(_, value)| value.clone())
        })
    };
    for term in ["xterm-kitty", "xterm-ghostty", "alacritty", "foot"] {
        assert!(of(&[("TERM", term)]), "{term}");
        assert!(!of(&[("TERM", term), ("TMUX", "/tmp/x")]), "{term} in tmux");
    }
    let xterm = ("TERM", "xterm-256color");
    assert!(of(&[xterm, ("TERM_PROGRAM", "vscode")]));
    assert!(of(&[xterm, ("VTE_VERSION", "7600")]));
    assert!(!of(&[xterm, ("VTE_VERSION", "4800")]));
    for vars in [
        &[xterm][..],
        &[("TERM", "linux")][..],
        &[("TERM", "screen-256color")][..],
        &[xterm, ("TERM_PROGRAM", "Apple_Terminal")][..],
        // It was started from one that does.
        &[("TERM", "linux"), ("TERM_PROGRAM", "vscode")][..],
        &[][..],
    ] {
        assert!(!of(vars), "{vars:?}");
    }
}
