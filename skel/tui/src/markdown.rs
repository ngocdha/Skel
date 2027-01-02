//! What the model writes, as styled rows: paragraphs wrapped at words, headings by their weight,
//! lists with their markers hanging, quotes behind a rule, code between two rules (its own rows
//! hold nothing but code, so a copied one is clean), tables in columns and a link's address
//! after its text. A formula (`math.rs`) and a Mermaid diagram are drawn, where they can be.

use std::iter::Peekable;

use pulldown_cmark::CodeBlockKind;
use pulldown_cmark::Event;
use pulldown_cmark::HeadingLevel;
use pulldown_cmark::Options;
use pulldown_cmark::Parser;
use pulldown_cmark::Tag;

use crate::printable::one_row;
use crate::printable::printable;
use crate::style;
use crate::text;
use crate::text::Line;
use crate::text::Link;
use crate::text::Span;
use crate::text::Style;
use crate::wrap::NO_BREAK;
use crate::wrap::fit;
use crate::wrap::line_width;
use crate::wrap::untabbed;
use crate::wrap::width as columns;
use crate::wrap::wrap;

mod drawing;
pub(crate) mod highlight;
mod math;
mod table;

/// The columns a nested block must leave to write in. Past this depth the nesting is no longer
/// drawn, and the text still is.
const MIN_ROOM: usize = 12;
/// The columns that prose takes at the most.
const PROSE: usize = 96;
/// The columns of the rules around code.
const CODE: usize = 24;
/// Blocks inside blocks that are walked as such; deeper ones are drawn as their text.
const DEEPEST: usize = 24;
/// The fences that are drawn.
const MATH: &str = "math";
const MERMAID: &str = "mermaid";
/// A list's bullet by how deep the list is.
const BULLETS: [&str; 2] = ["• ", "◦ "];

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// How the text is there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// It is still written: an address in it may not be whole, so none is a link, and a fence is its source.
    Growing,
    Whole,
    /// Whole, in the transcript, where a key shows the source under each diagram.
    Folded,
    Open,
}

/// `text` as rows of at most `width` columns.
pub(crate) fn render(text: &str, width: usize) -> Vec<Line> {
    rows(text, width, Shown::Whole)
}

/// The same for a text that is still written.
pub(crate) fn growing(text: &str, width: usize) -> Vec<Line> {
    rows(text, width, Shown::Growing)
}

/// The same for an answer in the transcript. With `open` the source of a diagram is under it.
pub(crate) fn answer(text: &str, width: usize, open: bool) -> Vec<Line> {
    rows(text, width, if open { Shown::Open } else { Shown::Folded })
}

/// Whether there may be a diagram in `text`: whether one is drawn is a matter of the width too.
pub(crate) fn may_fold(text: &str) -> bool {
    text.contains(MERMAID)
}

fn rows(text: &str, width: usize, shown: Shown) -> Vec<Line> {
    let found = math::found(text);
    let (text, formulas) = match &found {
        Some((marked, formulas)) => (marked.as_str(), formulas),
        None => (text, &math::Formulas::default()),
    };
    let parser = Parser::new_ext(text, options());
    let mut named: Vec<(usize, String, String)> = parser
        .reference_definitions()
        .iter()
        .map(|(label, link)| (link.span.start, label.to_string(), link.dest.to_string()))
        .collect();
    named.sort();
    let mut walker = Walker {
        events: parser.peekable(),
        used: vec![],
        width: width.max(1),
        rows: vec![],
        first: None,
        rest: Line::default(),
        gap: None,
        lists: 0,
        depth: 0,
        shown,
        formulas,
    };
    walker.blocks();
    // An address whose link is in a part of the answer printed apart.
    named.retain(|(_, label, _)| !walker.used.contains(&label.to_lowercase()));
    walker.blank(!named.is_empty());
    for (_, label, address) in named {
        let row = formulas.typed(&format!("[{label}]: {address}"));
        let row = printable(&row);
        let mut row = Line::styled(row, style::dim());
        if shown != Shown::Growing {
            bare(&mut row);
        }
        walker.put(&row);
    }
    walker.rows
}

/// Where the last top-level block of `text` starts, when it holds more than one: those before it
/// can no longer change as more is written.
pub(crate) fn last_block(text: &str) -> Option<usize> {
    let (mut depth, mut starts) = (0usize, 0);
    let mut last = 0;
    for (event, range) in Parser::new_ext(text, options()).into_offset_iter() {
        let opens = matches!(event, Event::Start(_));
        if depth == 0 && !matches!(event, Event::End(_)) {
            // An HTML block comes as its lines, and touching ones are one block.
            starts += 1;
            // Its line's own spaces go with it: they can be what makes it code.
            last = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
        }
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => debug_assert!(!opens),
        }
    }
    // Markdown sees a list or a heading in the middle of a formula.
    let last = math::around(text, last).unwrap_or(last);
    (starts > 1 && last > 0).then_some(last)
}

/// Makes links of the addresses that stand in `line` as they are. The whole word that one is in leads
/// there, a bracket around it too: a word in more pieces would be broken at other places.
fn bare(line: &mut Line) {
    let text = line.plain();
    let mut found: Vec<(std::ops::Range<usize>, Link)> = vec![];
    let mut from = 0;
    while let Some(start) = text[from..].find("http").map(|at| from + at) {
        from = start + "http".len();
        let before = text[..start].chars().next_back();
        if before.is_some_and(char::is_alphanumeric) {
            continue;
        }
        let rest = &text[start..];
        let ends = |c: char| c.is_whitespace() || c.is_control() || "<>\"`│".contains(c);
        let mut address = &rest[..rest.find(ends).unwrap_or(rest.len())];
        // What closes the sentence or the bracket around it is not part of it.
        while let Some(last) = address.chars().next_back() {
            let open = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' | '…' => None,
                ')' => Some('('),
                ']' => Some('['),
                '}' => Some('{'),
                _ => break,
            };
            if open
                .is_some_and(|open| address.matches(open).count() >= address.matches(last).count())
            {
                break;
            }
            address = &address[..address.len() - last.len_utf8()];
        }
        let named = address
            .split_once("://")
            .is_some_and(|(_, name)| !name.is_empty());
        if let Some(link) = Link::new(address).filter(|_| named) {
            let opens = |(at, c): (usize, char)| c.is_whitespace().then(|| at + c.len_utf8());
            let begins = text[..start].char_indices().rev().find_map(opens);
            from = rest
                .find(char::is_whitespace)
                .map_or(text.len(), |end| start + end);
            found.push((begins.unwrap_or(0)..from, link));
        }
    }
    if found.is_empty() {
        return;
    }
    let mut at = 0;
    let mut out = vec![];
    for span in std::mem::take(&mut line.spans) {
        let mut rest = span.content.as_str();
        while !rest.is_empty() {
            let own = found.iter().find(|(range, _)| range.end > at);
            // Up to where a link begins or ends, or all of it.
            let (link, end) = match own {
                Some((range, link)) if range.start <= at => (Some(*link), range.end),
                Some((range, _)) => (None, range.start),
                None => (None, usize::MAX),
            };
            let (piece, after) = rest.split_at(rest.len().min(end.saturating_sub(at)));
            let link = span.style.link.or(link);
            out.push(Span::styled(piece, span.style.to(link)));
            at += piece.len();
            rest = after;
        }
    }
    line.spans = out;
}

struct Walker<'a> {
    events: Peekable<Parser<'a>>,
    width: usize,
    rows: Vec<Line>,
    /// What the next row starts with, where it is not what the others do: a list's marker.
    first: Option<Line>,
    /// What every row starts with: a quote's rule, an item's indent.
    rest: Line,
    /// A blank row owed before the next row, if one comes.
    gap: Option<Line>,
    lists: usize,
    depth: usize,
    /// The labels of the links written by one, in lower case.
    used: Vec<String>,
    shown: Shown,
    formulas: &'a math::Formulas,
}

/// Whether `event` is part of a paragraph's text.
fn is_inline(event: &Event<'_>) -> bool {
    use pulldown_cmark::TagEnd;
    match event {
        Event::Start(tag) => matches!(
            tag,
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
        ),
        Event::End(tag) => matches!(
            tag,
            TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image
        ),
        Event::Html(_) | Event::Rule => false,
        _ => true,
    }
}

impl Walker<'_> {
    /// The blocks up to the end of the one they are in, its end taken too.
    fn blocks(&mut self) {
        // What came before in this container: a list right under an item's text stays close to it.
        let mut before = Before::Nothing;
        while let Some(event) = self.events.peek() {
            if is_inline(event) {
                let lines = self.inlines(Style::new());
                self.blank(before == Before::Block);
                self.put_all(lines);
                before = Before::Text;
                continue;
            }
            let Some(event) = self.events.next() else {
                return;
            };
            if matches!(event, Event::End(_)) {
                // A blank row asked for here and never drawn is not owed to what comes after.
                self.gap = None;
                return;
            }
            let close = before == Before::Text && matches!(event, Event::Start(Tag::List(_)));
            let more_html = before == Before::Html && matches!(event, Event::Html(_));
            self.blank(before != Before::Nothing && !close && !more_html);
            before = if matches!(event, Event::Html(_)) {
                Before::Html
            } else {
                Before::Block
            };
            self.depth += 1;
            if self.depth > DEEPEST && matches!(event, Event::Start(_)) {
                self.flat();
            } else {
                self.block(event);
            }
            self.depth -= 1;
        }
    }

    fn block(&mut self, event: Event<'_>) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let look = match level {
                    HeadingLevel::H1 => style::bold().with(text::UNDERLINED),
                    HeadingLevel::H2 => style::bold(),
                    HeadingLevel::H3 => style::bold().patch(style::italic()),
                    _ => style::italic(),
                };
                let lines = self.inlines(look);
                self.events.next();
                self.put_all(lines);
            }
            Event::Start(Tag::BlockQuote) => {
                let rule = Span::styled("│ ", style::dim());
                self.within(rule.clone(), rule, Self::blocks);
            }
            Event::Start(Tag::CodeBlock(kind)) => self.code(&kind),
            Event::Start(Tag::List(start)) => self.list(start),
            Event::Start(Tag::Table(aligns)) => self.table(aligns),
            Event::Start(Tag::HtmlBlock) => self.blocks(),
            Event::Start(_) => {
                let lines = self.inlines(Style::new());
                self.events.next();
                self.put_all(lines);
            }
            Event::Rule => {
                let rule = "─".repeat(self.room().min(40));
                self.exact(Line::styled(rule, style::dim()));
            }
            Event::Html(html) => {
                for line in html.lines() {
                    self.exact(Line::from(printable(&untabbed(line))));
                }
            }
            _ => {}
        }
    }

    /// A block too deep to walk: its text, up to its end.
    fn flat(&mut self) {
        let (mut depth, mut said) = (1, String::new());
        for event in self.events.by_ref() {
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth -= 1,
                Event::Text(text) | Event::Code(text) | Event::Html(text) => {
                    said.push_str(&text);
                    said.push(' ');
                }
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        self.put(&Line::from(printable(&self.formulas.typed(&said))));
    }

    /// The text up to the next block or end, a line for each hard break.
    fn inlines(&mut self, base: Style) -> Vec<Line> {
        let mut lines = vec![Line::default()];
        let mut styles = vec![base];
        // Each link open: its address, and where its text starts.
        let mut links: Vec<(String, usize, usize)> = vec![];
        while let Some(event) = self.events.next_if(is_inline) {
            let look = styles.last().copied().unwrap_or_default();
            let mut push = |text: String, look: Style| {
                if let Some(line) = lines.last_mut() {
                    line.spans.push(Span::styled(text, look));
                }
            };
            match event {
                Event::Text(text) => {
                    if let Some(line) = lines.last_mut() {
                        let drawn = self.formulas.drawn(&text, look);
                        line.spans.extend(drawn.spans);
                    }
                }
                Event::InlineHtml(text) => push(printable(&text), look),
                // Code keeps to one row where a row holds it.
                Event::Code(code) => {
                    let code = printable(&code).replace(' ', NO_BREAK.encode_utf8(&mut [0; 4]));
                    push(code, look.patch(style::code()));
                }
                Event::SoftBreak => push(" ".into(), look),
                Event::HardBreak => lines.push(Line::default()),
                Event::TaskListMarker(done) => {
                    let (mark, look) = if done {
                        ("✓ ", style::done())
                    } else {
                        ("☐ ", style::dim())
                    };
                    push(mark.into(), look);
                }
                Event::Start(tag) => styles.push(match tag {
                    Tag::Emphasis => look.patch(style::italic()),
                    Tag::Strong => look.patch(style::bold()),
                    Tag::Strikethrough => look.with(text::STRUCK),
                    Tag::Link { dest_url, id, .. } | Tag::Image { dest_url, id, .. } => {
                        self.used.push(id.to_lowercase());
                        let at = lines.last().map_or(0, |line| line.spans.len());
                        links.push((dest_url.to_string(), lines.len(), at));
                        look.with(text::UNDERLINED)
                    }
                    _ => look,
                }),
                Event::End(tag) => {
                    styles.pop();
                    use pulldown_cmark::TagEnd;
                    if matches!(tag, TagEnd::Link | TagEnd::Image)
                        && let Some((address, line, from)) = links.pop()
                    {
                        let from = if lines.len() == line { from } else { 0 };
                        let shown: String = lines
                            .last()
                            .and_then(|line| line.spans.get(from..))
                            .unwrap_or_default()
                            .iter()
                            .map(|span| span.content.as_str())
                            .collect();
                        let address = printable(&address);
                        let said = shown.replace(NO_BREAK, " ");
                        if !address.is_empty()
                            && said != address
                            && !address.starts_with('#')
                            && let Some(line) = lines.last_mut()
                        {
                            line.spans
                                .push(Span::styled(format!(" ({address})"), style::dim()));
                        }
                        // The address stands beside its words, so nobody is led elsewhere unseen.
                        let link = Link::new(&address).filter(|_| self.links());
                        let words = lines.last_mut().and_then(|line| line.spans.get_mut(from..));
                        for span in words.into_iter().flatten() {
                            span.style = span.style.to(link);
                        }
                    }
                }
                _ => {}
            }
        }
        if self.links() {
            lines.iter_mut().for_each(bare);
        }
        lines
    }

    fn list(&mut self, start: Option<u64>) {
        let bullet = BULLETS[self.lists % BULLETS.len()];
        self.lists += 1;
        let mut index = 0u64;
        // The list's own end is the first event that is not an item's start.
        while matches!(self.events.next(), Some(Event::Start(Tag::Item))) {
            let loose = matches!(self.events.peek(), Some(Event::Start(Tag::Paragraph)));
            self.blank(loose && index > 0);
            let marker = match start {
                Some(start) => format!("{}. ", start.saturating_add(index)),
                None => bullet.to_string(),
            };
            index += 1;
            let pad = " ".repeat(columns(&marker));
            // The item's own end is taken with its blocks.
            self.within(
                Span::styled(marker, style::dim()),
                Span::raw(pad),
                Self::blocks,
            );
        }
        self.lists -= 1;
    }

    fn code(&mut self, kind: &CodeBlockKind<'_>) {
        let info = match kind {
            CodeBlockKind::Fenced(info) => info.trim(),
            CodeBlockKind::Indented => "",
        };
        let formulas = self.formulas;
        if let Some(formula) = formulas.marked(info) {
            // The end of the fence that stands in its place.
            self.events.next();
            return self.formula(formula);
        }
        let language = info.split([' ', ',', '{']).next().unwrap_or_default();
        let mut code = String::new();
        for event in self.events.by_ref() {
            match event {
                Event::Text(text) => code.push_str(&text),
                Event::End(_) => break,
                _ => {}
            }
        }
        let drawing = match language {
            _ if self.shown == Shown::Growing => None,
            MATH => drawing::formula(code.trim(), self.room()),
            MERMAID => drawing::diagram(&code, self.room()),
            _ => None,
        };
        let Some(rows) = drawing else {
            return self.fenced(info, &code, language);
        };
        rows.into_iter().for_each(|row| self.exact(row));
        match self.shown {
            Shown::Folded if language == MERMAID => {
                self.exact(Line::styled("  source · ctrl+o", style::dim()));
                // What is set in a list or a quote is a row of its own by now.
                if let Some(row) = self.rows.last_mut() {
                    row.folds = true;
                }
            }
            Shown::Open if language == MERMAID => self.fenced(info, &code, language),
            _ => {}
        }
    }

    /// A formula on rows of its own, or as it was written where it is none or has no room.
    fn formula(&mut self, own: &math::Formula) {
        match drawing::formula(&own.tex, self.room()) {
            Some(rows) => rows.into_iter().for_each(|row| self.exact(row)),
            None => {
                for line in own.typed.lines() {
                    self.put(&Line::from(printable(&untabbed(line))));
                }
            }
        }
    }

    /// `code` between two rules, the first with `info` in it. They are short, so that they pass neither for a
    /// frame that the code outgrew nor for the full rule over the composer.
    fn fenced(&mut self, info: &str, code: &str, language: &str) {
        // A tab in the name would make its row wider than it is counted.
        let label = one_row(info);
        let named = columns(&label);
        let room = self.room().min(CODE.max(named + 5)).min(60);
        let rule = if label.is_empty() || named + 5 > room {
            "─".repeat(room)
        } else {
            format!("── {label} {}", "─".repeat(room - named - 4))
        };
        self.exact(Line::styled(rule, style::dim()));
        let mut commented = false;
        for line in code.trim_end_matches('\n').lines() {
            let line = printable(&untabbed(line));
            let line = highlight::next_line(&line, language, &mut commented);
            // Beside a quote's rule or in a list the terminal's second row would lose its place.
            if line_width(&self.rest) == 0 && self.first.is_none() {
                self.emit(line.whole());
            } else {
                self.exact(line);
            }
        }
        self.exact(Line::styled("─".repeat(room), style::dim()));
    }

    fn table(&mut self, aligns: Vec<pulldown_cmark::Alignment>) {
        let mut table = table::Table::new(aligns);
        while let Some(event) = self.events.next() {
            match event {
                Event::Start(Tag::TableHead | Tag::TableRow) => table.rows.push(vec![]),
                Event::Start(Tag::TableCell) => {
                    let lines = self.inlines(Style::new());
                    self.events.next();
                    let spans = lines.into_iter().flat_map(|line| line.spans);
                    if let Some(row) = table.rows.last_mut() {
                        row.push(Line::from(spans.collect::<Vec<_>>()));
                    }
                }
                Event::End(pulldown_cmark::TagEnd::Table) => break,
                _ => {}
            }
        }
        let (first, rest) = self.edges();
        for row in table.render(self.width, &first, &rest) {
            self.emit(row);
        }
    }

    /// Whether a click on an address opens it.
    fn links(&self) -> bool {
        self.shown != Shown::Growing
    }

    /// The columns left of the row's prefix.
    fn room(&self) -> usize {
        self.width.saturating_sub(line_width(&self.rest)).max(1)
    }

    /// What the next row starts with, and the rows it wraps onto.
    fn edges(&mut self) -> (Line, Line) {
        let first = self.first.take();
        let rest = self.rest.clone();
        (first.unwrap_or_else(|| rest.clone()), rest)
    }

    fn put_all(&mut self, lines: Vec<Line>) {
        for line in lines {
            self.put(&line);
        }
    }

    /// `line` wrapped into rows behind their prefixes. A line with nothing to read draws nothing.
    fn put(&mut self, line: &Line) {
        if line.spans.iter().all(|span| span.content.trim().is_empty()) {
            return;
        }
        let (first, rest) = self.edges();
        // A longer line of prose is hard to follow back to the next one.
        for row in wrap(line, self.width.min(PROSE), &first, &rest) {
            self.emit(row);
        }
    }

    /// `line` as it is, cut where the row ends: what is aligned by its columns, not its words.
    fn exact(&mut self, line: Line) {
        for row in fit(line, self.room()) {
            let (mut first, _) = self.edges();
            first.spans.extend(row.spans);
            self.emit(first);
        }
    }

    /// Asks for a blank row when `wanted`: behind what the rows here start with, less the spaces
    /// at its end.
    fn blank(&mut self, wanted: bool) {
        if !wanted || self.gap.is_some() {
            return;
        }
        let mut blank = self.rest.clone();
        while let Some(last) = blank.spans.last_mut() {
            last.content.truncate(last.content.trim_end().len());
            if !last.content.is_empty() {
                break;
            }
            blank.spans.pop();
        }
        self.gap = Some(blank);
    }

    fn emit(&mut self, row: Line) {
        let gap = self.gap.take().filter(|_| !self.rows.is_empty());
        self.rows.extend(gap);
        self.rows.push(row);
    }

    /// What `body` draws, behind `first` on its first row and `rest` on the others.
    fn within(&mut self, first: Span, rest: Span, body: fn(&mut Self)) {
        // No room left to nest in: the text is drawn where it is, without the mark.
        if line_width(&self.rest) + columns(&rest.content) + MIN_ROOM > self.width {
            return body(self);
        }
        let outer = self.rest.clone();
        let mut opening = self.first.take().unwrap_or_else(|| outer.clone());
        opening.spans.push(first);
        self.first = Some(opening);
        self.rest.spans.push(rest);
        body(self);
        // Nothing was drawn: the marker stands alone.
        if let Some(alone) = self.first.take() {
            self.emit(alone);
        }
        self.rest = outer;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    Nothing,
    Text,
    Html,
    Block,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str, width: usize) -> String {
        let rows = render(text, width);
        for row in &rows {
            assert!(line_width(row) <= width, "{row:?}");
        }
        let rows: Vec<String> = rows.iter().map(Line::plain).collect();
        rows.join("\n")
    }

    #[test]
    fn a_reply_reads_without_its_markup() {
        let text = "# Fix\n\nThe **median** of `a b` is [here](https://x.y).\n\n\
                    - one\n- two\n  1. deep\n  2. deeper\n- [x] checked\n\n> said\n> so\n";
        assert_eq!(
            shown(text, 60),
            "Fix\n\nThe median of a b is here (https://x.y).\n\n\
             • one\n• two\n  1. deep\n  2. deeper\n• ✓ checked\n\n│ said so"
        );
    }

    #[test]
    fn code_keeps_its_columns_between_two_rules() {
        assert_eq!(
            shown("Run:\n\n```sh\nif x\n\ty\n```\nthen", 20),
            "Run:\n\n── sh ──────────────\nif x\n    y\n────────────────────\n\nthen"
        );
    }

    #[test]
    fn loose_items_are_apart_and_a_table_has_columns() {
        assert_eq!(shown("1. a\n\n2. b\n\n   c", 20), "1. a\n\n2. b\n\n   c");
        assert_eq!(
            shown("| a | b |\n|---|--:|\n| x | 10 |", 30),
            "a   b\n─  ──\nx  10"
        );
    }

    const DIAGRAM: &str = "```mermaid\nflowchart LR\n  A[Lexer] --> B[Parser]\n```";

    const SOURCE: &str = "── mermaid ─────────────\nflowchart LR\n  A[Lexer] --> B[Parser]\n────────────────────────";

    fn rows(rows: &[Line]) -> String {
        rows.iter().map(Line::plain).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_diagram_is_drawn_and_its_source_is_a_key_away() {
        let drawn = "╭───────╮    ╭────────╮\n│ Lexer ├───→│ Parser │\n╰───────╯    ╰────────╯";
        assert_eq!(
            shown(&format!("So:\n\n{DIAGRAM}\n\nThen."), 60),
            format!("So:\n\n{drawn}\n\nThen.")
        );
        assert_eq!(
            rows(&answer(DIAGRAM, 60, false)),
            format!("{drawn}\n  source · ctrl+o")
        );
        assert_eq!(
            rows(&answer(DIAGRAM, 60, true)),
            format!("{drawn}\n{SOURCE}")
        );
    }

    /// Without the room, of a kind that is not drawn, or while it is still written.
    #[test]
    fn a_diagram_that_is_not_drawn_is_its_source() {
        assert_eq!(rows(&growing(DIAGRAM, 60)), SOURCE);
        assert!(rows(&answer(DIAGRAM, 8, false)).contains("flowchar"));
        assert_eq!(answer(DIAGRAM, 8, false), answer(DIAGRAM, 8, true));
        let other = DIAGRAM.replace("flowchart LR", "gantt");
        assert_eq!(
            rows(&answer(&other, 60, false)),
            SOURCE.replace("flowchart LR", "gantt")
        );
        assert_eq!(answer(&other, 60, false), answer(&other, 60, true));
        // A character by its number, and one that turns what follows around.
        for hides in ["&#27;]0;x&#7;", "&#8238;x", "\u{202e}x"] {
            let hostile = DIAGRAM.replace("Lexer", hides);
            let said = rows(&answer(&hostile, 80, false));
            assert!(said.contains("flowchart LR"), "{said}");
            assert!(!said.contains(['\u{1b}', '\u{202e}']), "{said}");
        }
    }

    #[test]
    fn nesting_without_end_neither_overflows_nor_widens() {
        let quotes = format!("{}deep", "> ".repeat(5_000));
        assert!(shown(&quotes, 30).contains("deep"));
        let lists: String = (0..200)
            .map(|n| format!("{}- x\n", "  ".repeat(n)))
            .collect();
        assert!(shown(&lists, 30).contains('x'));
    }

    #[test]
    fn what_could_drive_the_terminal_is_escaped() {
        let text = "a\u{1b}[2J `\u{1b}]0;x\u{7}` [l](http://\u{202e}x)\n\n```\n\u{1b}c\n```";
        assert!(!shown(text, 80).contains(['\u{1b}', '\u{7}', '\u{202e}']));
    }

    /// The links of `text`, each with the words that lead there, row by row.
    fn links(rows: &[Line]) -> Vec<(String, &'static str)> {
        let mut out: Vec<(String, &'static str)> = vec![];
        for row in rows {
            let mut fresh = true;
            for span in &row.spans {
                let Some(link) = span.style.link else {
                    fresh = true;
                    continue;
                };
                match out
                    .last_mut()
                    .filter(|own| !fresh && own.1 == link.address())
                {
                    Some(own) => own.0.push_str(&span.content),
                    None => out.push((span.content.clone(), link.address())),
                }
                fresh = false;
            }
        }
        out
    }

    #[test]
    fn an_address_is_a_link_whole_also_where_it_is_broken() {
        let of = |text: &str| links(&render(text, 40));
        let own = |words: &str, address: &'static str| (words.to_string(), address);
        assert_eq!(
            of("See [the *docs*](https://e.com/a) now."),
            [own("the docs (https://e.com/a)", "https://e.com/a")]
        );
        assert_eq!(
            of("<https://e.com/b>"),
            [own("https://e.com/b", "https://e.com/b")]
        );
        // What the sentence adds is not part of it, and brackets of its own are.
        for (text, address) in [
            ("Look at https://e.com/c.", "https://e.com/c"),
            ("See (http://e.com/d_e_f), or", "http://e.com/d_e_f"),
            (
                "https://e.com/x_(y)?z=1&w=2!",
                "https://e.com/x_(y)?z=1&w=2",
            ),
            ("`https://e.com/g`", "https://e.com/g"),
            ("**https://e.com/h**:", "https://e.com/h"),
        ] {
            let found = of(text);
            assert_eq!(found.len(), 1, "{text}: {found:?}");
            assert!(found[0].0.contains(address), "{text}: {found:?}");
            assert_eq!(found[0].1, address, "{text}");
        }
        assert_eq!(of("See https://e.com/c now")[0].0, "https://e.com/c");
        let long = "https://e.com/a/path/that/is/much/longer/than/one/row/is/wide";
        let broken = of(long);
        assert!(broken.len() > 1, "{broken:?}");
        assert!(broken.iter().all(|(_, address)| *address == long));
        let words: String = broken.iter().map(|(words, _)| words.as_str()).collect();
        assert_eq!(words, long);
    }

    #[test]
    fn only_the_web_is_a_link_and_nothing_while_it_is_written() {
        for text in [
            "[a](file:///etc/passwd)",
            "[a](javascript:alert)",
            "[a](mailto:a@e.com)",
            "[a](#part)",
            "ahttps://e.com",
            "http and https:// alone",
            "httpx://e.com",
        ] {
            assert_eq!(links(&render(text, 60)), [], "{text}");
        }
        assert_eq!(links(&growing("[a](https://e.com) https://e.co", 60)), []);
        // Nothing in an address can end the sequence it is sent in.
        let rows = render("[a](<https://e.com/\u{1b}\\\u{7}\u{9c}é x>)", 60);
        let address = links(&rows)[0].1;
        assert!(
            address.bytes().all(|byte| (0x21..0x7f).contains(&byte)),
            "{address}"
        );
        assert!(address.ends_with("%C3%A9%20x"), "{address}");
        // What is shown is the same with links and without.
        let text = "See [the *docs*](https://e.com/a), https://e.com/b_c and `https://e.com/d e`.";
        for width in 5..60 {
            let rows = |rows: Vec<Line>| -> Vec<String> { rows.iter().map(Line::plain).collect() };
            assert_eq!(rows(render(text, width)), rows(growing(text, width)));
        }
    }

    #[test]
    fn an_address_is_shown_with_its_link_or_alone() {
        assert_eq!(
            shown("See [docs][A].\n\n[a]: http://x.y", 40),
            "See docs (http://x.y)."
        );
        assert_eq!(
            shown("One.\n\n[a]: http://x.y", 40),
            "One.\n\n[a]: http://x.y"
        );
        assert_eq!(
            shown("[b]: http://z\n[a]: http://x", 40),
            "[b]: http://z\n[a]: http://x"
        );
    }

    #[test]
    fn the_last_block_is_the_one_that_may_change() {
        assert_eq!(last_block("one"), None);
        assert_eq!(last_block("one\n\ntwo"), Some(5));
        assert_eq!(last_block("- a\n- b\n\n  c"), None);
        assert_eq!(last_block("one\n\n    code"), Some(5));
        let text = "one\n\n```\na\n\nb";
        assert_eq!(last_block(text), Some(5));
    }
}
