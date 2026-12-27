//! Line-based shell output limits for Skel's model-facing command results.
//!
//! Progress output is collapsed to what a terminal would finally show on each
//! line, and long output keeps whole lines from the head and tail around one
//! marker line that names the omitted line range.

use std::borrow::Cow;

/// Share of the cut budget given to the head. The tail gets the rest.
const HEAD_SHARE_DIVISOR: usize = 3;

/// Keeps only the text after the last carriage return on each line.
///
/// `"\r\n"` is a plain line ending and becomes `"\n"`. Carriage returns at the
/// end of a line are ignored, so a progress line that ends with `"\r"` keeps
/// its last state.
pub fn collapse_carriage_returns(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    let text = text.replace("\r\n", "\n");
    let mut collapsed = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        let body = body.trim_end_matches('\r');
        let shown = body.rsplit_once('\r').map_or(body, |(_, after)| after);
        collapsed.push_str(shown);
        collapsed.push_str(newline);
    }
    Cow::Owned(collapsed)
}

/// Cuts `text` to at most `max_bytes`, keeping whole lines: about one third of
/// the budget from the head and two thirds from the tail.
///
/// The omitted lines are replaced by one marker line of the form
/// `[… lines A-B of N omitted …]`, where `A-B` is the 1-based inclusive range
/// and `N` the total line count. When `full_output_path` is given, the marker
/// also names the file that holds the complete output.
///
/// When whole lines would keep less than half of the budget, for example when
/// a single line is longer than the budget, the cut falls back to characters
/// and the marker reads `[… C chars in lines A-B of N omitted …]`.
///
/// Text that already fits is returned unchanged. A budget too small for the
/// marker returns the marker alone.
pub fn truncate_lines_head_tail(
    text: &str,
    max_bytes: usize,
    full_output_path: Option<&str>,
) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }

    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let total_lines = lines.len();

    let available = max_bytes.saturating_sub(lines_marker_reserve(total_lines, full_output_path));

    let (head_count, tail_count) = choose_lines(&lines, available);
    let kept: usize = lines[..head_count]
        .iter()
        .chain(&lines[total_lines - tail_count..])
        .map(|line| line.len())
        .sum();

    if kept.saturating_mul(2) < available
        && let Some(cut) = truncate_chars_head_tail(text, total_lines, max_bytes, full_output_path)
    {
        return cut;
    }

    let mut out = String::with_capacity(max_bytes);
    for line in &lines[..head_count] {
        out.push_str(line);
    }
    out.push_str(&omitted_lines_marker(
        head_count + 1,
        total_lines - tail_count,
        total_lines,
        full_output_path,
    ));
    out.push('\n');
    for line in &lines[total_lines - tail_count..] {
        out.push_str(line);
    }
    out
}

/// Cuts text that may already hold a cut. The new marker replaces the old one,
/// keeps the name of the saved file and still counts lines of the full output,
/// so the model can read the range it names.
pub fn recut_lines_head_tail(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some((at, old)) = lines
        .iter()
        .enumerate()
        .find_map(|(at, line)| Some((at, LineCut::parse(line.trim_end_matches('\n'))?)))
    else {
        return truncate_lines_head_tail(text, max_bytes, /*full_output_path*/ None);
    };
    let available = max_bytes.saturating_sub(lines_marker_reserve(old.total, old.path));
    // Only lines on either side of the old marker can stay.
    let fit = |budget: usize, lines: &mut dyn Iterator<Item = &&str>| {
        let mut used = 0;
        lines
            .take_while(|line| {
                used += line.len();
                used <= budget
            })
            .count()
    };
    let head = fit(available / HEAD_SHARE_DIVISOR, &mut lines[..at].iter());
    let head_bytes: usize = lines[..head].iter().map(|line| line.len()).sum();
    let tail = fit(available - head_bytes, &mut lines[at + 1..].iter().rev());
    let resume = lines.len() - tail;
    // Lines before the output, such as a result header, have no number.
    let first = old.first.saturating_sub(at - head).max(1);
    let last = old.last + (resume - at - 1);
    let mut out = lines[..head].concat();
    out.push_str(&omitted_lines_marker(first, last, old.total, old.path));
    out.push('\n');
    out.push_str(&lines[resume..].concat());
    out
}

/// A marker line that `omitted_lines_marker` wrote, now or before 27 December
/// 2026, when it named the first omitted line and not how many there are.
/// Saved sessions hold the older form.
struct LineCut<'a> {
    first: usize,
    last: usize,
    total: usize,
    path: Option<&'a str>,
}

impl<'a> LineCut<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let body = line.strip_prefix("[… lines ")?.strip_suffix(" …]")?;
        let (range, rest) = body.split_once(" of ")?;
        let (first, last) = range.split_once('-')?;
        let (total, suffix) = rest.split_once(" omitted")?;
        let first: usize = first.parse().ok()?;
        let last: usize = last.parse().ok()?;
        let path = match suffix {
            "" => None,
            _ => {
                let named = suffix.strip_prefix("; full output: ")?;
                let range = read_hint(first, last);
                let from = format!(". Read it from offset={first} or search it with rg -n");
                Some(
                    named
                        .strip_suffix(range.as_str())
                        .or_else(|| named.strip_suffix(from.as_str()))?,
                )
            }
        };
        Some(Self {
            first,
            last,
            total: total.parse().ok()?,
            path,
        })
    }
}

/// Picks how many whole lines to keep from each end within `available` bytes.
/// At least one line is always omitted.
fn choose_lines(lines: &[&str], available: usize) -> (usize, usize) {
    let total_lines = lines.len();
    let head_budget = available / HEAD_SHARE_DIVISOR;

    let mut head_count = 0;
    let mut head_used = 0;
    while head_count + 1 < total_lines && head_used + lines[head_count].len() <= head_budget {
        head_used += lines[head_count].len();
        head_count += 1;
    }

    // The tail may use whatever the head left over.
    let tail_budget = available - head_used;
    let mut tail_count = 0;
    let mut tail_used = 0;
    while head_count + tail_count + 1 < total_lines {
        let line = lines[total_lines - 1 - tail_count];
        if tail_used + line.len() > tail_budget {
            break;
        }
        tail_used += line.len();
        tail_count += 1;
    }

    // Hand any budget the tail could not use back to the head.
    let remaining = available - head_used - tail_used;
    let mut extra = 0;
    while head_count + tail_count + 1 < total_lines && extra + lines[head_count].len() <= remaining
    {
        extra += lines[head_count].len();
        head_count += 1;
    }

    (head_count, tail_count)
}

/// Character cut used when whole lines cannot fill the budget. Returns `None`
/// when the budget cannot hold the marker.
fn truncate_chars_head_tail(
    text: &str,
    total_lines: usize,
    max_bytes: usize,
    full_output_path: Option<&str>,
) -> Option<String> {
    // Two newlines may surround the marker.
    let reserve = omitted_chars_marker(
        text.len(),
        total_lines,
        total_lines,
        total_lines,
        full_output_path,
    )
    .len()
        + 2;
    let available = max_bytes.checked_sub(reserve).filter(|bytes| *bytes > 0)?;

    let head_end = text.floor_char_boundary(available / HEAD_SHARE_DIVISOR);
    let tail_bytes = available - head_end;
    let tail_start = text.ceil_char_boundary(text.len() - tail_bytes);
    if tail_start <= head_end {
        return None;
    }

    let head = &text[..head_end];
    let omitted = &text[head_end..tail_start];
    let tail = &text[tail_start..];
    let first_line = line_number_at(text, head_end);
    let last_line = line_number_at(text, tail_start - 1);
    let marker = omitted_chars_marker(
        omitted.chars().count(),
        first_line,
        last_line,
        total_lines,
        full_output_path,
    );

    let mut out = String::with_capacity(max_bytes);
    out.push_str(head);
    if !head.is_empty() && !head.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&marker);
    out.push('\n');
    out.push_str(tail);
    Some(out)
}

/// 1-based line number of the byte at `offset`.
fn line_number_at(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

fn omitted_lines_marker(
    first: usize,
    last: usize,
    total: usize,
    full_output_path: Option<&str>,
) -> String {
    format!(
        "[… lines {first}-{last} of {total} omitted{} …]",
        full_output_lines_suffix(full_output_path, first, last)
    )
}

/// Room for the widest marker, and its newline, that a cut of `total` lines
/// can write: every number in it is at most `total`.
fn lines_marker_reserve(total: usize, full_output_path: Option<&str>) -> usize {
    // With a range of one line the count of lines is one digit.
    let marker = omitted_lines_marker(total, total, total, full_output_path);
    let count = match full_output_path {
        Some(_) => total.to_string().len() - 1,
        None => 0,
    };
    marker.len() + count + 1
}

fn omitted_chars_marker(
    chars: usize,
    first: usize,
    last: usize,
    total: usize,
    full_output_path: Option<&str>,
) -> String {
    format!(
        "[… {chars} chars in lines {first}-{last} of {total} omitted{} …]",
        full_output_chars_suffix(full_output_path)
    )
}

/// Names the saved file and how to reach the omitted part: `read` with the
/// range of the omitted lines, or a search with `rg -n`.
fn full_output_lines_suffix(full_output_path: Option<&str>, first: usize, last: usize) -> String {
    full_output_path.map_or_else(String::new, |path| {
        format!("; full output: {path}{}", read_hint(first, last))
    })
}

/// The arguments that make `read` return lines `first` to `last` and no more.
/// Without the count a page ran on into the tail, which the model already has.
fn read_hint(first: usize, last: usize) -> String {
    let count = (last + 1).saturating_sub(first);
    format!(". Read it with offset={first} limit={count} or search it with rg -n")
}

/// Character cuts happen when whole lines do not fill the budget, as when one
/// line is longer than it, so point at shell tools rather than `read`.
fn full_output_chars_suffix(full_output_path: Option<&str>) -> String {
    full_output_path.map_or_else(String::new, |path| {
        format!("; full output: {path}. Search it with rg -n or slice bytes from the shell")
    })
}

#[cfg(test)]
#[path = "lines_tests.rs"]
mod tests;
