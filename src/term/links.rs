//! Finding the link under the pointer.

use super::Term;
use super::cell::flag;

/// Schemes that may be opened. Anything else a program prints is ignored, since
/// opening an unknown scheme could start any application.
const SCHEMES: [&str; 6] = [
    "https://",
    "http://",
    "ftp://",
    "file://",
    "mailto:",
    "gemini://",
];

/// How many wrapped rows a link may cover.
const MAX_ROWS: i64 = 32;

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LinkHit {
    pub uri: String,
    /// Cells the link covers: line, first column, one past the last column.
    pub cells: Vec<(i64, usize, usize)>,
}

impl Term {
    /// The link at a cell on screen: one the program marked, or a plain URL.
    pub fn link_at(&self, y: usize, x: usize) -> Option<LinkHit> {
        let line = self.point(y, x, x).line;
        let row = self.row_at(line)?;
        let link = row
            .cells
            .get(x)
            .and_then(|c| row.extra(c))
            .and_then(|e| e.link.clone());
        let Some(link) = link else {
            return self.url_at(line, x);
        };
        if !is_openable(&link.uri) {
            return None;
        }
        // Everything on screen that belongs to the same link lights up with it.
        let mut cells = Vec::new();
        for y in 0..self.size.rows {
            let line = self.point(y, 0, 0).line;
            let Some(row) = self.row_at(line) else {
                continue;
            };
            for (x, cell) in row.cells.iter().enumerate() {
                if row
                    .extra(cell)
                    .is_some_and(|e| e.link.as_ref() == Some(&link))
                {
                    add_cell(&mut cells, line, x);
                }
            }
        }
        Some(LinkHit {
            uri: link.uri.clone(),
            cells,
        })
    }

    fn url_at(&self, line: i64, x: usize) -> Option<LinkHit> {
        let mut first = line;
        while line - first < MAX_ROWS && self.row_at(first - 1).is_some_and(|r| r.wrapped) {
            first -= 1;
        }
        // The whole line as text, with the cell each byte came from.
        let (mut text, mut places) = (String::new(), Vec::new());
        let mut target = None;
        for at in first..line + MAX_ROWS {
            let Some(row) = self.row_at(at) else { break };
            for (col, cell) in row.cells.iter().enumerate() {
                if (at, col) == (line, x) {
                    target = Some(text.len());
                }
                if !cell.has(flag::SPACER | flag::WRAP_SPACER) {
                    text.push(cell.ch);
                    places.resize(text.len(), (at, col));
                }
            }
            if !row.wrapped {
                break;
            }
        }
        let target = target?;
        let (from, to) = urls(&text).find(|&(from, to)| from <= target && target < to)?;
        let mut cells = Vec::new();
        for &(line, x) in &places[from..to] {
            add_cell(&mut cells, line, x);
        }
        Some(LinkHit {
            uri: text[from..to].to_owned(),
            cells,
        })
    }
}

fn add_cell(cells: &mut Vec<(i64, usize, usize)>, line: i64, x: usize) {
    match cells.last_mut() {
        Some(last) if last.0 == line && x >= last.1 && x <= last.2 => last.2 = last.2.max(x + 1),
        _ => cells.push((line, x, x + 1)),
    }
}

pub fn is_openable(uri: &str) -> bool {
    SCHEMES.iter().any(|s| {
        uri.get(..s.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(s))
    }) && !uri.chars().any(char::is_control)
}

/// Byte ranges of the URLs in a line of text.
fn urls(text: &str) -> impl Iterator<Item = (usize, usize)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        loop {
            let rest = &text[at..];
            let from = SCHEMES.iter().filter_map(|s| rest.find(s)).min()? + at;
            let stop = |c: char| c.is_whitespace() || c.is_control() || "<>\"{}|\\^`".contains(c);
            let mut to = text[from..].find(stop).map_or(text.len(), |n| from + n);
            // Punctuation at the end belongs to the sentence, and so does a
            // closing bracket that was not opened inside the URL.
            while let Some(c) = text[from..to].chars().next_back() {
                let url = &text[from..to];
                let unmatched = |open, close| {
                    c == close && url.matches(close).count() > url.matches(open).count()
                };
                if !(".,;:!?'*".contains(c) || unmatched('(', ')') || unmatched('[', ']')) {
                    break;
                }
                to -= c.len_utf8();
            }
            at = to.max(from + 1);
            while !text.is_char_boundary(at) {
                at += 1;
            }
            let scheme = SCHEMES.iter().find(|s| text[from..].starts_with(**s))?;
            if to > from + scheme.len() {
                return Some((from, to));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<&str> {
        urls(text).map(|(a, b)| &text[a..b]).collect()
    }

    #[test]
    fn finds_urls_in_sentences() {
        assert_eq!(
            found("see https://a.org/x?y=1#z, ok"),
            ["https://a.org/x?y=1#z"]
        );
        assert_eq!(
            found("(http://a.org/b_(c)) http://d."),
            ["http://a.org/b_(c)", "http://d"]
        );
        assert_eq!(
            found("<mailto:me@a.org> [https://é.fr/é]"),
            ["mailto:me@a.org", "https://é.fr/é"]
        );
        assert!(found("https:// nothing http://...").is_empty());
    }

    #[test]
    fn opens_only_known_schemes() {
        assert!(is_openable("HTTPS://a.org"));
        for bad in [
            "javascript:alert(1)",
            "steam://run/1",
            "",
            "/etc/passwd",
            "http://a\nb",
        ] {
            assert!(!is_openable(bad), "{bad}");
        }
    }
}
