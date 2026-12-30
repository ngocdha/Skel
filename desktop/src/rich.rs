//! Rich text from the clipboard as Markdown, where the plain text beside it lost something: where a
//! link leads, or which cell of a table a word is in. Anything else is pasted as the plain text that it
//! came with. The toolkit made the HTML safe before; here it only has to be read.

/// The longest HTML that is looked at, in bytes. What is longer is pasted plain.
const MOST: usize = 1 << 20;
/// The deepest list that is told by its indent.
const DEEPEST: usize = 8;

/// `html` as Markdown, if it has a link or a table.
pub fn markdown(html: &str) -> Option<String> {
    if html.len() > MOST {
        return None;
    }
    let mut own = Writer::default();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            own.text(rest);
            break;
        };
        own.text(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |end| &after[end + 3..]);
            continue;
        }
        let Some(tag) = Tag::read(rest) else {
            // A sign that begins no tag.
            own.text("<");
            rest = &rest[1..];
            continue;
        };
        rest = &rest[tag.length..];
        // What is in these is no text.
        if !tag.closes && matches!(tag.name.as_str(), "style" | "script" | "title") {
            let end = format!("</{}", tag.name);
            rest = find_plain(rest, &end).map_or("", |at| &rest[at..]);
            continue;
        }
        own.tag(&tag);
    }
    own.finish()
}

/// Where `what`, in small letters, is in `text` in any case.
fn find_plain(text: &str, what: &str) -> Option<usize> {
    let what = what.as_bytes();
    let mut all = text.as_bytes().windows(what.len());
    all.position(|own| own.eq_ignore_ascii_case(what))
}

#[derive(Debug, Default)]
struct Tag {
    name: String,
    closes: bool,
    href: Option<String>,
    /// How many bytes it takes.
    length: usize,
}

impl Tag {
    /// The one that `text` begins with.
    fn read(text: &str) -> Option<Self> {
        let mut own = Self::default();
        let mut rest = text.strip_prefix('<')?;
        if let Some(after) = rest.strip_prefix('/') {
            own.closes = true;
            rest = after;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '!' || c == '?') {
            return None;
        }
        let end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/');
        let end = end.unwrap_or(rest.len());
        own.name = rest[..end].to_ascii_lowercase();
        rest = &rest[end..];
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
            if let Some(after) = rest.strip_prefix('>') {
                own.length = text.len() - after.len();
                return Some(own);
            }
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))?;
            let name = &rest[..end];
            rest = rest[end..].trim_start();
            let Some(after) = rest.strip_prefix('=') else {
                if end == 0 {
                    return None;
                }
                continue;
            };
            let after = after.trim_start();
            let value;
            match after.chars().next()? {
                quote @ ('"' | '\'') => {
                    let end = after[1..].find(quote)?;
                    value = &after[1..=end];
                    rest = &after[end + 2..];
                }
                _ => {
                    let end = after.find(|c: char| c.is_whitespace() || c == '>')?;
                    value = &after[..end];
                    rest = &after[end..];
                }
            }
            if name.eq_ignore_ascii_case("href") {
                own.href = Some(plain(value));
            }
        }
    }
}

/// `text` with the characters that its entities stand for.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // No name of one that is known here is longer.
        let end = rest.bytes().take(12).position(|own| own == b';');
        let known = end.and_then(|end| Some((entity(&rest[1..end])?, end)));
        match known {
            Some((own, end)) => {
                out.push(own);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let number = match number.strip_prefix(['x', 'X']) {
            Some(own) => u32::from_str_radix(own, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(number);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        _ => return None,
    })
}

/// A table that is being read.
#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
    /// The cell that is open.
    cell: Option<String>,
}

#[derive(Default)]
struct Writer {
    out: String,
    /// The open links: where each leads, and where its words begin in what is written now.
    links: Vec<(String, usize)>,
    /// The tables that are open, the innermost last.
    tables: Vec<Table>,
    /// The open lists: the number of the next entry, where they have some.
    lists: Vec<Option<usize>>,
    /// Inside of `pre`, where every space counts.
    keeps: usize,
    /// There was something that the plain text does not have.
    more: bool,
}

impl Writer {
    /// Where words go now: into the open cell, or on.
    fn at(&mut self) -> &mut String {
        match self
            .tables
            .iter_mut()
            .rev()
            .find_map(|own| own.cell.as_mut())
        {
            Some(cell) => cell,
            None => &mut self.out,
        }
    }

    fn text(&mut self, text: &str) {
        let text = plain(text);
        // What stands between the cells is only how the HTML is laid out.
        if self.tables.last().is_some_and(|own| own.cell.is_none()) {
            return;
        }
        let keeps = self.keeps > 0;
        let out = self.at();
        if keeps {
            return out.push_str(&text);
        }
        for c in text.chars() {
            match c.is_whitespace() {
                true if out.is_empty() || out.ends_with([' ', '\n']) => {}
                true => out.push(' '),
                false => out.push(c),
            }
        }
    }

    /// Ends the line, and leaves one empty if `apart`.
    fn line(&mut self, apart: bool) {
        // A cell is one line of the table.
        if self.tables.iter().any(|own| own.cell.is_some()) {
            return self.text(" ");
        }
        while self.out.ends_with(' ') {
            self.out.pop();
        }
        let wanted = if apart { 2 } else { 1 };
        let there = self.out.len() - self.out.trim_end_matches('\n').len();
        if !self.out.is_empty() {
            let more = wanted.max(there) - there;
            self.out.extend(std::iter::repeat_n('\n', more));
        }
    }

    fn tag(&mut self, tag: &Tag) {
        let opens = !tag.closes;
        match tag.name.as_str() {
            "a" if opens => {
                let to = tag.href.clone().unwrap_or_default();
                let from = self.at().len();
                self.links.push((to, from));
            }
            "a" => {
                if let Some((to, from)) = self.links.pop() {
                    self.link(&to, from);
                }
            }
            "br" => self.line(false),
            "p" | "blockquote" | "ul" | "ol" | "pre" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.block(&tag.name, opens);
            }
            "div" | "section" | "article" | "header" | "footer" | "dt" | "dd" => self.line(false),
            "li" if opens => {
                self.line(false);
                let deep = self.lists.len().clamp(1, DEEPEST) - 1;
                let sign = match self.lists.last_mut() {
                    Some(Some(next)) => {
                        *next += 1;
                        format!("{}. ", *next - 1)
                    }
                    _ => "- ".to_owned(),
                };
                let lead = "  ".repeat(deep);
                self.at().push_str(&format!("{lead}{sign}"));
            }
            "li" => self.line(false),
            "table" if opens => {
                self.line(true);
                self.tables.push(Table::default());
            }
            "table" => {
                self.end_cell();
                if let Some(own) = self.tables.pop() {
                    self.table(&own.rows);
                }
            }
            "tr" if opens => {
                self.end_cell();
                if let Some(own) = self.tables.last_mut() {
                    own.rows.push(vec![]);
                }
            }
            "td" | "th" if opens => {
                self.end_cell();
                if let Some(own) = self.tables.last_mut() {
                    own.cell = Some(String::new());
                }
            }
            "td" | "th" | "tr" => self.end_cell(),
            _ => {}
        }
    }

    fn block(&mut self, name: &str, opens: bool) {
        let inner = !self.lists.is_empty();
        match name {
            "ul" | "ol" if opens => {
                self.line(!inner);
                self.lists.push((name == "ol").then_some(1));
                return;
            }
            "ul" | "ol" => drop(self.lists.pop()),
            "pre" if opens => self.keeps += 1,
            "pre" => self.keeps = self.keeps.saturating_sub(1),
            _ => {}
        }
        // The words of an entry can be in a paragraph of their own.
        let begins = self.out.ends_with("- ") || self.out.ends_with(". ");
        if !(opens && inner && begins) {
            self.line(!inner);
        }
        if opens && let Some(level) = name.strip_prefix('h').and_then(|own| own.parse().ok()) {
            let sign = "#".repeat(level);
            self.at().push_str(&format!("{sign} "));
        }
    }

    /// Makes a link of what was written since `from`.
    fn link(&mut self, to: &str, from: usize) {
        let web = ["https://", "http://", "mailto:"];
        let web = web.iter().any(|own| to.starts_with(own));
        let out = self.at();
        // It can have begun in another cell.
        let Some(words) = out.get(from..).map(str::trim).filter(|_| web) else {
            return;
        };
        // An address that is written out says it already, and a picture has no words.
        if words.is_empty() || words == to || words.contains('\n') {
            return;
        }
        let words = words.replace('[', "\\[").replace(']', "\\]");
        let ends = out.ends_with(' ');
        let begins = out[from..].starts_with(' ');
        // Neither a space nor a bracket may end it early.
        let to = to
            .replace(' ', "%20")
            .replace('(', "%28")
            .replace(')', "%29");
        out.truncate(from);
        let space = |has: bool| if has { " " } else { "" };
        out.push_str(&format!("{}[{words}]({to}){}", space(begins), space(ends)));
        self.more = true;
    }

    fn end_cell(&mut self) {
        let Some(own) = self.tables.last_mut() else {
            return;
        };
        let Some(cell) = own.cell.take() else { return };
        if own.rows.is_empty() {
            own.rows.push(vec![]);
        }
        let cell = cell.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(row) = own.rows.last_mut() {
            row.push(cell.replace('|', "\\|"));
        }
    }

    fn table(&mut self, rows: &[Vec<String>]) {
        let wide = rows.iter().map(Vec::len).max().unwrap_or_default();
        let rows = rows.iter().filter(|own| !own.is_empty());
        // One that only lays a page out has one column, and one in another is a part of its cell.
        if wide < 2 || !self.tables.is_empty() {
            for cell in rows.flatten() {
                self.line(false);
                self.at().push_str(cell);
            }
            return self.line(false);
        }
        self.line(true);
        for (nth, row) in rows.enumerate() {
            let cells = (0..wide).map(|at| row.get(at).map_or("", String::as_str));
            let cells: Vec<&str> = cells.collect();
            self.out.push_str(&format!("| {} |\n", cells.join(" | ")));
            if nth == 0 {
                self.out.push_str(&format!("|{}\n", " --- |".repeat(wide)));
            }
        }
        self.out.push('\n');
        self.more = true;
    }

    fn finish(mut self) -> Option<String> {
        // What was cut off in a table is not lost.
        while !self.tables.is_empty() {
            self.end_cell();
            if let Some(own) = self.tables.pop() {
                self.table(&own.rows);
            }
        }
        let own = self.out.trim();
        (self.more && !own.is_empty()).then(|| own.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(html: &str) -> String {
        markdown(html).unwrap_or_else(|| "plain".into())
    }

    #[test]
    fn a_link_keeps_where_it_leads() {
        assert_eq!(
            of(
                r#"<meta charset="utf-8"><p>See <a class=x href="https://a.b/c?d=1&amp;e=2">the  docs</a>, and <b>go</b>.</p>"#
            ),
            "See [the docs](https://a.b/c?d=1&e=2), and go."
        );
        assert_eq!(
            of("<a href='https://a.b/x (1)'>a [b]</a>"),
            "[a \\[b\\]](https://a.b/x%20%281%29)"
        );
        // One that says its address, leads nowhere, or is for a program is no news.
        for html in [
            "<a href=\"https://a.b\">https://a.b</a>",
            "<a>x</a>",
            "<a href=\"#top\">x</a>",
            "<a href=\"javascript:x()\">x</a>",
            "<a href=\"https://a.b\"><img src=x></a>",
        ] {
            assert_eq!(of(html), "plain", "{html}");
        }
    }

    #[test]
    fn a_table_keeps_its_cells() {
        let html = "<table><thead><tr><th>Name</th><th>Size</th></tr></thead>
            <tbody><tr><td>a|b</td><td><p>1</p><p>2</p></td></tr><tr><td>c</td></tr></tbody></table><p>End</p>";
        assert_eq!(
            of(html),
            "| Name | Size |\n| --- | --- |\n| a\\|b | 1 2 |\n| c |  |\n\nEnd"
        );
        // One column is how a page is laid out.
        assert_eq!(of("<table><tr><td>a</td></tr></table>"), "plain");
        // A cut one has what came.
        assert!(of("<table><tr><td>a</td><td>b").starts_with("| a | b |"));
    }

    #[test]
    fn lists_headings_and_code_stay_readable_beside_a_link() {
        let link = "<a href=https://a.b>x</a>";
        let html = format!(
            "<h2>Head</h2><ul><li>one</li><li><p>two</p><ol><li>in</li><li>side</li></ol></li></ul>\
             <pre>a\n  b</pre><script>no()</script><style>no</style>{link}"
        );
        assert_eq!(
            of(&html),
            "## Head\n\n- one\n- two\n  1. in\n  2. side\n\na\n  b\n\n[x](https://a.b)"
        );
    }

    #[test]
    fn what_plain_text_has_too_is_left_to_it() {
        // An editor puts its colours on the clipboard.
        assert_eq!(
            of("<div><span style=\"color:red\">fn</span> x()</div>"),
            "plain"
        );
        for odd in [
            "",
            "<",
            "a < b",
            "<a",
            "<a href",
            "<a href=\"",
            "<!--",
            "&#xffffffff;",
            "</",
        ] {
            assert_eq!(of(odd), "plain", "{odd}");
        }
        assert_eq!(
            markdown(&"<a href=https://a.b>x</a>".repeat(MOST / 20)),
            None
        );
    }
}
