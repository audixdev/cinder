//! Resizing the primary screen: long lines are wrapped again to the new width.

use std::collections::VecDeque;

use super::cell::{Cell, Row, flag};

/// Cursor position, relative to the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pos {
    pub x: usize,
    pub y: usize,
    pub pending_wrap: bool,
}

pub fn reflow(
    history: &mut VecDeque<Row>,
    grid: &mut Vec<Row>,
    cursor: Pos,
    cols: usize,
    rows: usize,
    limit: usize,
) -> Pos {
    let old_rows = grid.len();
    let old_cols = grid.first().map_or(cols, |r| r.cells.len());
    let used = grid
        .iter()
        .rposition(|r| r.wrapped || r.occupied() > 0)
        .map_or(0, |i| i + 1)
        .max(cursor.y + 1);
    let old_start = history.len();
    let cursor_row = old_start + cursor.y;
    history.extend(grid.drain(..).take(used));

    let (mut lines, start, mut pos) = if old_cols == cols {
        (
            std::mem::take(history),
            old_start,
            Pos {
                y: cursor_row,
                ..cursor
            },
        )
    } else {
        rewrap(history, old_start, cursor_row, cursor, cols)
    };

    // A screen that was full stays pinned to the bottom, pulling lines back out
    // of the scrollback as it grows. Otherwise the top stays where it is.
    let mut top = lines.len().saturating_sub(rows);
    if used < old_rows {
        top = top.max(start);
    }
    top = top.min(pos.y);

    grid.extend(lines.drain(top..).take(rows));
    grid.resize_with(rows, Row::default);
    for row in grid.iter_mut() {
        row.resize(cols);
    }
    let excess = lines.len().saturating_sub(limit);
    lines.drain(..excess);
    *history = lines;
    pos.y -= top;
    pos
}

fn rewrap(
    history: &mut VecDeque<Row>,
    old_start: usize,
    cursor_row: usize,
    cursor: Pos,
    cols: usize,
) -> (VecDeque<Row>, usize, Pos) {
    let mut out = VecDeque::with_capacity(history.len());
    let mut line: Vec<Cell> = Vec::new();
    let mut start_at = None;
    let mut cursor_at = None;
    let mut start = 0;
    let mut pos = Pos {
        x: 0,
        y: 0,
        pending_wrap: false,
    };
    let last = history.len().wrapping_sub(1);

    for (i, mut row) in history.drain(..).enumerate() {
        if i == old_start {
            start_at = Some(line.len());
        }
        if i == cursor_row {
            cursor_at = Some(line.len() + cursor.x + cursor.pending_wrap as usize);
        }
        if row.wrapped && i != last {
            if row.cells.last().is_some_and(|c| c.has(flag::WRAP_SPACER)) {
                row.cells.pop();
            }
            line.append(&mut row.cells);
            continue;
        }
        let keep = row.occupied();
        line.extend_from_slice(&row.cells[..keep]);

        // Cut the whole line into rows, noting where each one begins.
        let first = out.len();
        let mut begin = 0;
        let mut begins = vec![];
        loop {
            let mut end = (begin + cols).min(line.len());
            let mut cells = line[begin..end].to_vec();
            let more = end < line.len();
            if more && cols > 1 && cells.last().is_some_and(|c| c.has(flag::WIDE)) {
                *cells.last_mut().unwrap() = Cell {
                    flags: flag::WRAP_SPACER,
                    ..Cell::BLANK
                };
                end -= 1;
            }
            begins.push(begin);
            let used = cells.len();
            out.push_back(Row {
                cells,
                wrapped: more,
                used,
            });
            if !more {
                break;
            }
            begin = end;
        }
        let locate = |at: usize| begins.partition_point(|&b| b <= at) - 1;
        if let Some(at) = start_at.take() {
            start = first + locate(at);
        }
        if let Some(at) = cursor_at.take() {
            let r = locate(at);
            let x = at - begins[r];
            pos = Pos {
                x: x.min(cols - 1),
                y: first + r,
                pending_wrap: x == cols,
            };
        }
        line.clear();
    }
    (out, start, pos)
}
