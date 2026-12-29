//! Find in the session: the bar and its search are OpenCode's, and here it learns what this window
//! shows. It looks through what was said, in all of the session that is shown and not only on the
//! screen.

use opencode_feature_find::Find;
use opencode_feature_find::FindHost;
use opencode_feature_find::HighlightBatchCallback;
use opencode_kernel::AppEnv;
use opencode_kit::model::Transcript;
use rune::KeyEvent;
use rune::Tx;
use rune::Waker;
use session_view::disclosure::Disclosures;

use crate::app::App;
use crate::app::Stage;

impl AppEnv for App {
    fn clock(&self) -> f64 {
        self.clock
    }
    fn now_ms(&self) -> i64 {
        self.now_ms
    }
    fn waker(&self) -> Option<Waker> {
        self.wake.clone()
    }
    fn active_session_id(&self) -> Option<&str> {
        self.talk.as_ref().map(|talk| talk.feed.name())
    }
}

impl FindHost for App {
    fn find(&self) -> &Find {
        &self.find
    }
    fn find_mut(&mut self) -> &mut Find {
        &mut self.find
    }
    fn transcript(&self, session: &str) -> Option<&Transcript> {
        let feed = &self.talk.as_ref()?.feed;
        (session == feed.name()).then(|| feed.transcript())
    }
    fn transcript_version(&self, _: &str) -> u64 {
        self.talk.as_ref().map_or(0, |talk| talk.feed.rev())
    }
    /// A fenced `ui` block is drawn as code here.
    fn code_block_lang(&self, _: &str) -> bool {
        false
    }
    fn expanded(&self) -> &Disclosures {
        &self.view.expanded
    }
    fn expanded_mut(&mut self) -> &mut Disclosures {
        &mut self.view.expanded
    }
    fn composer_focused_mut(&mut self) -> &mut bool {
        &mut self.edit.focused
    }

    fn visible_timeline_rows(&self, session: &str) -> Vec<String> {
        self.view.ends.recall.marks(session).visible()
    }
    fn surrounding_timeline_rows(
        &self,
        session: &str,
        accept: &dyn Fn(&str) -> bool,
    ) -> (Option<String>, Option<String>) {
        let marks = self.view.ends.recall.marks(session);
        let Some((rows, shown)) = marks.drawn_rows() else {
            return (None, None);
        };
        let key = |at| {
            let row = rows.get(at).filter(|row| accept(&row.key));
            row.map(|row| row.key.clone())
        };
        let before = (0..shown.start).rev().find_map(key);
        (before, (shown.end..rows.len()).find_map(key))
    }
    fn timeline_header_inset(&self, session: &str) -> f32 {
        self.view.ends.recall.marks(session).header_inset()
    }
    fn timeline_view_drawn_rect(&self, session: &str) -> Option<[f32; 4]> {
        self.view.ends.recall.marks(session).view_drawn_rect()
    }
    fn timeline_row_drawn_rect(&self, session: &str, row: &str) -> Option<[f32; 4]> {
        self.view.ends.recall.marks(session).row_drawn_rect(row)
    }
    fn read_timeline_highlights(
        &mut self,
        session: &str,
        keys: Vec<String>,
        tx: &mut Tx,
        done: HighlightBatchCallback,
    ) -> bool {
        let scroll = format!("scroll-{session}");
        tx.read_highlights_after_layout(scroll, keys, move |app: &mut App, batch, tx| {
            done(app, batch, tx);
        });
        true
    }
    /// In a narrow window the changes and the sessions lie over it, and in a wide one what has the
    /// whole width.
    fn timeline_visible(&self) -> bool {
        !self.over() && (self.wide() || !self.side_open())
    }
    fn reveal_timeline(&mut self, _: &str, tx: &mut Tx) {
        self.leave_tab(tx);
        self.uncover();
    }
    fn handle_input_fallback_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        self.shortcut(ev, tx)
    }
}

impl App {
    /// Opens the bar, or goes back to what is written in it.
    pub fn open_find(&mut self, tx: &mut Tx) {
        if self.talk.is_some() && self.stage != Stage::Opening {
            self.filter.focused = false;
            opencode_feature_find::open(self, tx);
        }
    }

    /// Nothing is looked for in the next session.
    pub fn forget_find(&mut self) {
        self.find = Find::default();
        if let Some(wake) = self.wake.clone() {
            self.find.set_waker(wake);
        }
        self.finds = false;
    }

    /// Takes what the search found. Once the bar is closed, the keys go back to the session.
    pub fn poll_find(&mut self, tx: &mut Tx) -> bool {
        let changed = opencode_feature_find::poll(self, tx);
        let open = self.find.is_open();
        if std::mem::replace(&mut self.finds, open) && !open && self.stage == Stage::Live {
            self.give_back_keys(tx);
        }
        changed
    }
}
