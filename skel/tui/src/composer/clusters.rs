//! What a person sees as one character can be several: a letter and the marks on it, a family, a
//! flag. The keys go over it whole, as they do over a mark that stands for a paste (`marks.rs`).

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::Composer;

/// Joins emoji into one, and shapes letters in some scripts.
const JOINER: char = '\u{200d}';

impl Composer {
    /// The last place before `at` where the cursor may stand.
    pub(super) fn stop_before(&self, at: usize) -> usize {
        let start = self.line_start_at(at);
        if at == start {
            return at.saturating_sub(1);
        }
        let stops = self.stops_in(start..self.line_end_at(at));
        stops.into_iter().rfind(|stop| *stop < at).unwrap_or(start)
    }

    /// The first place after `at` where the cursor may stand.
    pub(super) fn stop_after(&self, at: usize) -> usize {
        let end = self.line_end_at(at);
        if at == end {
            return (at + 1).min(self.text.len());
        }
        let stops = self.stops_in(self.line_start_at(at)..end);
        stops.into_iter().find(|stop| *stop > at).unwrap_or(end)
    }

    /// Every place where the cursor may stand, in order.
    pub(super) fn stops(&self) -> Vec<usize> {
        let mut stops = vec![];
        let mut start = 0;
        loop {
            let end = self.line_end_at(start);
            stops.extend(self.stops_in(start..end));
            if end == self.text.len() {
                return stops;
            }
            start = end + 1;
        }
    }

    /// The same in `line`, one whole line without its break, which no character goes over.
    fn stops_in(&self, line: Range<usize>) -> Vec<usize> {
        let mut at = line.start;
        let mut stops = vec![at];
        while at < line.end {
            if let Some(end) = self.mark_after(at) {
                at = end;
                stops.push(at);
                continue;
            }
            let marked = (at + 1..line.end).find(|at| self.mark_after(*at).is_some());
            let plain: String = self.text[at..marked.unwrap_or(line.end)].iter().collect();
            for cluster in plain.graphemes(true) {
                at += cluster.chars().count();
                stops.push(at);
            }
        }
        stops
    }

    /// Where what Backspace takes begins. Of a letter with marks that is the last mark, so that a
    /// wrong tone can be typed again. An emoji, a flag or a paste goes whole.
    pub(super) fn rubbed(&self) -> usize {
        let start = self.stop_before(self.at);
        let whole = self.mark_before(self.at).is_some() || is_sign(&self.text[start..self.at]);
        match whole {
            true => start,
            false => self.at.saturating_sub(1),
        }
    }
}

/// Whether `cluster` is one sign made of several characters, most of which mean nothing alone.
fn is_sign(cluster: &[char]) -> bool {
    let part = |c: &char| {
        matches!(c,
            // What picks how the character before it looks, a key's cap, half a flag, a skin tone,
            // and the letters of a region's flag.
            '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}' | '\u{20e3}'
            | '\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}')
    };
    // Between letters the joiner is one more mark.
    let joined = cluster.contains(&JOINER) && cluster.first().is_some_and(|c| !c.is_alphabetic());
    joined || cluster.iter().any(part)
}
