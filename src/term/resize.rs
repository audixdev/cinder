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

pub struct Reflowed {
    pub cursor: Pos,
    /// For every old row, counted from the oldest scrollback line, its new
    /// position relative to the top of the screen; negative is scrollback.
    pub moved: Vec<isize>,
}

pub fn reflow(
    history: &mut VecDeque<Row>,
    grid: &mut Vec<Row>,
    cursor: Pos,
    cols: usize,
    rows: usize,
    limit: usize,
) -> Reflowed {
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

    // `map` holds the new row of every old one, counted from the oldest line.
    let (mut lines, map, mut pos) = if old_cols == cols {
        let map = (0..history.len()).collect();
        (
            std::mem::take(history),
            map,
            Pos {
                y: cursor_row,
                ..cursor
            },
        )
    } else {
        rewrap(history, cursor_row, cursor, cols)
    };

    // A screen that was full stays pinned to the bottom, pulling lines back out
    // of the scrollback as it grows. Otherwise the top stays where it is.
    let mut top = lines.len().saturating_sub(rows);
    if used < old_rows {
        top = top.max(map[old_start]);
    }
    top = top.min(pos.y);
    let moved = map.iter().map(|&row| row as isize - top as isize).collect();

    grid.extend(lines.drain(top..).take(rows));
    grid.resize_with(rows, Row::default);
    for row in grid.iter_mut() {
        row.resize(cols);
    }
    let excess = lines.len().saturating_sub(limit);
    lines.drain(..excess);
    *history = lines;
    pos.y -= top;
    Reflowed { cursor: pos, moved }
}

fn rewrap(
    history: &mut VecDeque<Row>,
    cursor_row: usize,
    cursor: Pos,
    cols: usize,
) -> (VecDeque<Row>, Vec<usize>, Pos) {
    let mut out = VecDeque::with_capacity(history.len());
    let mut map = Vec::with_capacity(history.len());
    let mut line = Row::default();
    // Where in the current line each of its old rows began.
    let mut starts: Vec<usize> = Vec::new();
    let mut cursor_at = None;
    let mut pos = Pos {
        x: 0,
        y: 0,
        pending_wrap: false,
    };
    let last = history.len().wrapping_sub(1);

    for (i, mut row) in history.drain(..).enumerate() {
        starts.push(line.cells.len());
        if i == cursor_row {
            cursor_at = Some(line.cells.len() + cursor.x + cursor.pending_wrap as usize);
        }
        let more = row.wrapped && i != last;
        if more && row.cells.last().is_some_and(|c| c.has(flag::WRAP_SPACER)) {
            row.cells.pop();
        }
        let keep = if more {
            row.cells.len()
        } else {
            row.occupied()
        };
        for cell in &row.cells[..keep] {
            let mut cell = *cell;
            if let Some(extra) = row.extra(&cell) {
                cell.extra = line.add_extra(extra.clone());
            }
            line.cells.push(cell);
        }
        if more {
            continue;
        }

        // Cut the whole line into rows, noting where each one begins.
        let first = out.len();
        let mut begins = vec![];
        let mut begin = 0;
        loop {
            let mut end = (begin + cols).min(line.cells.len());
            let more = end < line.cells.len();
            let split_wide = more && cols > 1 && line.cells[end - 1].has(flag::WIDE);
            end -= split_wide as usize;
            let mut part = Row {
                wrapped: more,
                ..Row::default()
            };
            part.cells.reserve_exact(end - begin + split_wide as usize);
            for cell in &line.cells[begin..end] {
                let mut cell = *cell;
                if let Some(extra) = line.extra(&cell) {
                    cell.extra = part.add_extra(extra.clone());
                }
                part.cells.push(cell);
            }
            if split_wide {
                part.cells.push(Cell {
                    flags: flag::WRAP_SPACER,
                    ..Cell::BLANK
                });
            }
            part.used = part.cells.len();
            begins.push(begin);
            out.push_back(part);
            if !more {
                break;
            }
            begin = end;
        }
        let locate = |at: usize| begins.partition_point(|&b| b <= at) - 1;
        map.extend(starts.drain(..).map(|at| first + locate(at)));
        if let Some(at) = cursor_at.take() {
            let r = locate(at);
            let x = at - begins[r];
            pos = Pos {
                x: x.min(cols - 1),
                y: first + r,
                pending_wrap: x == cols,
            };
        }
        line = Row::default();
    }
    (out, map, pos)
}
