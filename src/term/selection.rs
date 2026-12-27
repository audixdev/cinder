//! Selecting text with the mouse.

use super::Term;
use super::cell::{Row, flag};

/// A place in the text. `line` counts from the first line ever printed, so it
/// stays valid while output scrolls.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Point {
    pub line: i64,
    /// The edge between cells nearest to the pointer.
    pub edge: usize,
    /// The cell under the pointer.
    pub cell: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Character,
    Word,
    Line,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
    pub unit: Unit,
}

/// Selected cells from `start` up to but not including `end`, as (line, column).
pub type Span = ((i64, usize), (i64, usize));

impl Term {
    /// Turns a cell on screen into a place in the text.
    pub fn point(&self, y: usize, cell: usize, edge: usize) -> Point {
        let cols = self.size.cols;
        Point {
            line: self.scrolled + y.min(self.size.rows - 1) as i64 - self.view as i64,
            edge: edge.min(cols),
            cell: cell.min(cols - 1),
        }
    }

    pub fn select(&mut self, point: Point, unit: Unit) {
        self.selection = Some(Selection {
            anchor: point,
            head: point,
            unit,
        });
    }

    pub fn extend_selection(&mut self, head: Point) {
        if let Some(s) = &mut self.selection {
            s.head = head;
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selected_span().is_some()
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Forgets the selection if these screen rows, about to change, are part of it.
    pub(super) fn touch(&mut self, from: usize, to: usize) {
        if let Some(s) = self.selection {
            let (first, last) = (
                s.anchor.line.min(s.head.line),
                s.anchor.line.max(s.head.line),
            );
            if first <= self.scrolled + to as i64 && last >= self.scrolled + from as i64 {
                self.selection = None;
            }
        }
    }

    pub(super) fn row_at(&self, line: i64) -> Option<&Row> {
        let y = line - self.scrolled;
        if y >= 0 {
            return self.grid.get(y as usize);
        }
        if self.alt {
            return None;
        }
        self.history
            .get(usize::try_from(self.history.len() as i64 + y).ok()?)
    }

    pub fn selected_span(&self) -> Option<Span> {
        let s = self.selection?;
        let (a, b) = if s.anchor <= s.head {
            (s.anchor, s.head)
        } else {
            (s.head, s.anchor)
        };
        let span = match s.unit {
            Unit::Character => ((a.line, a.edge), (b.line, b.edge)),
            Unit::Word => (
                self.word_at(a.line, a.cell)?.0,
                self.word_at(b.line, b.cell)?.1,
            ),
            Unit::Line => {
                let mut first = a.line;
                while self.row_at(first - 1).is_some_and(|r| r.wrapped) {
                    first -= 1;
                }
                let mut last = b.line;
                while self.row_at(last).is_some_and(|r| r.wrapped)
                    && self.row_at(last + 1).is_some()
                {
                    last += 1;
                }
                ((first, 0), (last, self.size.cols))
            }
        };
        (span.0 < span.1).then_some(span)
    }

    /// The word around a cell, which may run on over wrapped lines.
    fn word_at(&self, line: i64, cell: usize) -> Option<Span> {
        let class = |line: i64, x: usize| -> Option<u8> {
            let row = self.row_at(line)?;
            let mut c = row.cells.get(x).copied().unwrap_or(super::Cell::BLANK);
            if c.has(flag::SPACER) && x > 0 {
                c = row.cells[x - 1];
            }
            Some(if c.ch == ' ' {
                0
            } else if self.word_separators.contains(c.ch) {
                1
            } else {
                2
            })
        };
        let here = class(line, cell)?;
        let cols = self.size.cols;
        let (mut start, mut end) = ((line, cell), (line, cell + 1));
        // A separator is selected on its own.
        if here == 1 {
            return Some((start, end));
        }
        loop {
            let before = if start.1 > 0 {
                (start.0, start.1 - 1)
            } else if self.row_at(start.0 - 1).is_some_and(|r| r.wrapped) {
                (start.0 - 1, cols - 1)
            } else {
                break;
            };
            if class(before.0, before.1) != Some(here) {
                break;
            }
            start = before;
        }
        loop {
            let after = if end.1 < cols {
                end
            } else if self.row_at(end.0).is_some_and(|r| r.wrapped) {
                (end.0 + 1, 0)
            } else {
                break;
            };
            if class(after.0, after.1) != Some(here) {
                break;
            }
            end = (after.0, after.1 + 1);
        }
        Some((start, end))
    }

    /// The selected text. Wrapped lines are joined again, and blanks at the end
    /// of lines are left out.
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selected_span()?;
        let mut out = String::new();
        for line in start.0..=end.0 {
            let Some(row) = self.row_at(line) else {
                continue;
            };
            let from = if line == start.0 { start.1 } else { 0 };
            let to = if line == end.0 { end.1 } else { self.size.cols };
            let to = to.min(if row.wrapped {
                row.cells.len()
            } else {
                row.occupied()
            });
            for cell in row.cells.get(from..to).unwrap_or_default() {
                row.push_text(cell, &mut out);
            }
            if line != end.0 && !row.wrapped {
                out.push('\n');
            }
        }
        (!out.is_empty()).then_some(out)
    }
}
