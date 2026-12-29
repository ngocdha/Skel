//! An answer's words as they are drawn while it grows: its end mended so that what is still being
//! written does not flash its markup and then change shape. A last line whose shape is not known
//! yet waits for its end (a fence's or a form's opening, a table's row, a line of markers alone);
//! rows of a table whose rule has not come yet wait for it; a code span or `**` left open is
//! closed. Inside a fence nothing is changed: its code is drawn as it comes.

use std::borrow::Cow;

/// What a line may open that its end decides: a fence, a form's marker, a formula, a table's row.
const OPENINGS: [&str; 6] = ["```", "~~~", "> [!", "$$", "|", "<"];

/// `text`, mended at its end for drawing while it grows.
pub(crate) fn mended(text: &str) -> Cow<'_, str> {
    let (body, last) = text.rsplit_once('\n').unwrap_or(("", text));
    if in_fence(body) {
        return Cow::Borrowed(text);
    }
    let mut kept = text;
    // A line not ended yet whose shape its end decides waits.
    let opening = last.trim_start();
    let markers = |c: char| "-*_=#>`~:+|.0123456789 ".contains(c);
    let unsure = OPENINGS.iter().any(|open| opening.starts_with(open));
    if !opening.is_empty() && (unsure || opening.chars().all(markers)) {
        kept = body;
    }
    // Rows of a table whose rule has not come: a paragraph of `|` lines until it does.
    let start = kept.rfind("\n\n").map_or(0, |at| at + 2);
    let paragraph = kept.get(start..).unwrap_or_default();
    let row = |line: &str| line.trim_start().starts_with('|');
    if !paragraph.is_empty() && paragraph.lines().all(row) && !paragraph.lines().any(rule) {
        kept = kept.get(..start).unwrap_or_default();
    }
    // Markers still being written wait: a closing one comes back as the closer.
    kept = kept.trim_end_matches(['*', '`', '~']);
    let closers = match in_fence(kept) {
        true => String::new(),
        false => closers(kept.get(start.min(kept.len())..).unwrap_or_default()),
    };
    match (closers.is_empty(), kept.len() == text.len()) {
        (true, true) => Cow::Borrowed(text),
        (true, false) => Cow::Borrowed(kept),
        (false, _) => Cow::Owned(format!("{kept}{closers}")),
    }
}

/// Whether the text ends inside a fence: an odd number of lines open or close one.
fn in_fence(text: &str) -> bool {
    let fences = text.lines().filter(|line| {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    });
    fences.count() % 2 == 1
}

/// Whether `line` is a table's rule: `|---|:--:|`.
fn rule(line: &str) -> bool {
    let line = line.trim();
    line.contains('-') && line.chars().all(|c| "|-: ".contains(c))
}

/// What closes the code span and the strong emphasis the last paragraph leaves open.
fn closers(paragraph: &str) -> String {
    let mut code = false;
    let mut strong = false;
    let mut chars = paragraph.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '`' => code = !code,
            '*' if !code && chars.peek() == Some(&'*') => {
                chars.next();
                strong = !strong;
            }
            _ => {}
        }
    }
    let mut closers = String::new();
    if code {
        closers.push('`');
    } else if strong {
        closers.push_str("**");
    }
    closers
}

#[cfg(test)]
#[path = "mend_tests.rs"]
mod tests;
