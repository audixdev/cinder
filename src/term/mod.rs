//! Terminal state: the screen, the scrollback and the modes programs can set.
//! `parser.rs` turns escape sequences into calls on this.

pub mod cell;
mod parser;
mod resize;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use unicode_width::UnicodeWidthChar;

use crate::color::Palette;
use crate::config::Config;
use cell::{Cell, Row, flag};
use resize::Pos;

/// A program that starts a synchronized update and hangs must not freeze us.
const SYNC_TIMEOUT: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
    /// Cell size in physical pixels.
    pub cell_w: usize,
    pub cell_h: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorShape {
    Block,
    Underline,
    Bar,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub reverse_video: bool,
    pub origin: bool,
    pub autowrap: bool,
    pub insert: bool,
    pub newline: bool,
    pub show_cursor: bool,
    pub focus_events: bool,
    pub alternate_scroll: bool,
    pub bracketed_paste: bool,
    /// Mouse tracking mode: 0 (off), 9, 1000, 1002 or 1003.
    pub mouse: u16,
    pub mouse_sgr: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            app_cursor: false,
            app_keypad: false,
            reverse_video: false,
            origin: false,
            autowrap: true,
            insert: false,
            newline: false,
            show_cursor: true,
            focus_events: false,
            alternate_scroll: true,
            bracketed_paste: false,
            mouse: 0,
            mouse_sgr: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Cursor {
    x: usize,
    y: usize,
    /// The last column was just written; the next character goes on a new line.
    pending_wrap: bool,
    /// Colours and attributes for new text. Its `ch` is always a space.
    pen: Cell,
    /// Whether G0 and G1 hold the line-drawing set, and which one is in use.
    line_drawing: [bool; 2],
    charset: usize,
    origin: bool,
}

impl Default for Cursor {
    fn default() -> Self {
        Cursor {
            x: 0,
            y: 0,
            pending_wrap: false,
            pen: Cell::BLANK,
            line_drawing: [false; 2],
            charset: 0,
            origin: false,
        }
    }
}

/// Everything the renderer needs for one frame, copied out under the lock.
#[derive(Default)]
pub struct Frame {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Cell>,
    pub cursor: Option<(usize, usize, CursorShape)>,
    pub palette: Option<Palette>,
    pub reverse_video: bool,
}

pub struct Term {
    size: Size,
    grid: Vec<Row>,
    /// The screen not in use: the primary one while the alternate is shown.
    other: Vec<Row>,
    alt: bool,
    history: VecDeque<Row>,
    history_limit: usize,
    /// Lines the view is scrolled up into the scrollback.
    view: usize,
    cursor: Cursor,
    /// Saved cursors of the primary and alternate screens.
    saved: [Cursor; 2],
    /// Scroll region, inclusive.
    top: usize,
    bottom: usize,
    tabs: Vec<bool>,
    modes: Modes,
    cursor_shape: CursorShape,
    last_char: char,
    theme: Palette,
    palette: Palette,
    title: String,
    title_changed: bool,
    bell: bool,
    sync_since: Option<Instant>,
    /// The screen as it was when the current synchronized update began.
    held: Option<Frame>,
    replies: Vec<u8>,
}

impl Term {
    pub fn new(size: Size, config: &Config) -> Self {
        let size = Size {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            ..size
        };
        Term {
            size,
            grid: vec![Row::new(size.cols); size.rows],
            other: vec![Row::new(size.cols); size.rows],
            alt: false,
            history: VecDeque::new(),
            history_limit: config.scrollback,
            view: 0,
            cursor: Cursor::default(),
            saved: [Cursor::default(); 2],
            top: 0,
            bottom: size.rows - 1,
            tabs: default_tabs(size.cols),
            modes: Modes::default(),
            cursor_shape: CursorShape::Block,
            last_char: ' ',
            theme: config.palette.clone(),
            palette: config.palette.clone(),
            title: String::new(),
            title_changed: false,
            bell: false,
            sync_since: None,
            held: None,
            replies: Vec::new(),
        }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn modes(&self) -> Modes {
        self.modes
    }

    pub fn is_alt(&self) -> bool {
        self.alt
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Bytes to send back to the program, such as answers to queries.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    /// The new title, if it changed since the last call.
    pub fn take_title(&mut self) -> Option<String> {
        std::mem::take(&mut self.title_changed).then(|| self.title.clone())
    }

    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell)
    }

    /// How long drawing should still wait for a synchronized update to end.
    pub fn sync_remaining(&self) -> Option<Duration> {
        SYNC_TIMEOUT
            .checked_sub(self.sync_since?.elapsed())
            .filter(|d| !d.is_zero())
    }

    /// Whether there is a complete picture to draw right now.
    pub fn drawable(&self) -> bool {
        self.held.is_some() || self.sync_remaining().is_none()
    }

    /// Fills `frame` with what should be on screen. During a synchronized
    /// update that is the picture from before it, so a program that sends them
    /// back to back is still drawn. Returns false if there is nothing new.
    pub fn draw_frame(&mut self, frame: &mut Frame) -> bool {
        if self.sync_remaining().is_none() {
            self.held = None;
            self.snapshot(frame);
            return true;
        }
        let held = self.held.take();
        held.map(|f| *frame = f).is_some()
    }

    fn set_sync(&mut self, on: bool) {
        if on && self.sync_since.is_none() {
            let mut frame = self.held.take().unwrap_or_default();
            self.snapshot(&mut frame);
            self.held = Some(frame);
        }
        self.sync_since = on.then(Instant::now);
    }

    // ---- View and drawing ----

    /// Moves the view; positive is up, into the scrollback.
    pub fn scroll_view(&mut self, lines: isize) {
        if !self.alt {
            self.view = self
                .view
                .saturating_add_signed(lines)
                .min(self.history.len());
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        self.view = 0;
    }

    pub fn view_offset(&self) -> usize {
        self.view
    }

    fn view_row(&self, y: usize) -> &Row {
        if y < self.view {
            &self.history[self.history.len() - self.view + y]
        } else {
            &self.grid[y - self.view]
        }
    }

    pub fn snapshot(&self, frame: &mut Frame) {
        frame.cols = self.size.cols;
        frame.rows = self.size.rows;
        frame.cells.clear();
        for y in 0..self.size.rows {
            frame.cells.extend_from_slice(&self.view_row(y).cells);
            frame.cells.resize((y + 1) * self.size.cols, Cell::BLANK);
        }
        let y = self.cursor.y + self.view;
        frame.cursor = (self.modes.show_cursor && y < self.size.rows).then_some((
            self.cursor.x,
            y,
            self.cursor_shape,
        ));
        if frame.palette.as_ref() != Some(&self.palette) {
            frame.palette = Some(self.palette.clone());
        }
        frame.reverse_video = self.modes.reverse_video;
    }

    /// Visible text with trailing blanks removed, one line per row.
    pub fn visible_text(&self) -> String {
        let mut out = String::new();
        for y in 0..self.size.rows {
            let row = self.view_row(y);
            let text = row.cells[..row.occupied()]
                .iter()
                .filter(|c| !c.has(flag::SPACER | flag::WRAP_SPACER))
                .map(|c| c.ch);
            out.extend(text);
            out.push('\n');
        }
        out.truncate(out.trim_end().len());
        out
    }

    // ---- Resizing ----

    pub fn resize(&mut self, size: Size) {
        let size = Size {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            ..size
        };
        let (cols, rows) = (size.cols, size.rows);
        let changed = (cols, rows) != (self.size.cols, self.size.rows);
        self.size = size;
        if !changed {
            return;
        }

        // While the alternate screen is up, the primary's cursor is the saved one.
        let (primary, alternate) = if self.alt {
            (&mut self.other, &mut self.grid)
        } else {
            (&mut self.grid, &mut self.other)
        };
        let cursor = if self.alt {
            &mut self.saved[0]
        } else {
            &mut self.cursor
        };
        let old = Pos {
            x: cursor.x,
            y: cursor.y.min(primary.len() - 1),
            pending_wrap: cursor.pending_wrap,
        };
        let new = resize::reflow(
            &mut self.history,
            primary,
            old,
            cols,
            rows,
            self.history_limit,
        );
        (cursor.x, cursor.y, cursor.pending_wrap) = (new.x, new.y, new.pending_wrap);

        alternate.resize_with(rows, || Row::new(cols));
        for row in alternate.iter_mut() {
            row.resize(cols);
            row.wrapped = false;
        }

        for c in self.saved.iter_mut().chain([&mut self.cursor]) {
            c.x = c.x.min(cols - 1);
            c.y = c.y.min(rows - 1);
        }
        self.top = 0;
        self.bottom = rows - 1;
        self.tabs = default_tabs(cols);
        self.view = self.view.min(self.history.len());
    }

    // ---- Writing text ----

    fn put_char(&mut self, c: char) {
        // Plain text in the middle of a line, which is nearly all output.
        let cursor = &mut self.cursor;
        if (' '..='~').contains(&c)
            && !cursor.line_drawing[cursor.charset]
            && !self.modes.insert
            && !cursor.pending_wrap
        {
            let row = &mut self.grid[cursor.y];
            let x = cursor.x;
            if x + 1 < row.cells.len() && !row.cells[x].has(flag::WIDE | flag::SPACER) {
                row.cells[x] = Cell {
                    ch: c,
                    ..cursor.pen
                };
                row.used = row.used.max(x + 1);
                cursor.x = x + 1;
                self.last_char = c;
                return;
            }
        }
        self.put_char_slow(c);
    }

    fn put_char_slow(&mut self, c: char) {
        let c = if self.cursor.line_drawing[self.cursor.charset] {
            line_drawing(c)
        } else {
            c
        };
        let width = if c < '\x7f' {
            1
        } else {
            c.width().unwrap_or(0)
        };
        // Combining characters come with the text shaping milestone.
        if width == 0 || width > self.size.cols {
            return;
        }
        self.last_char = c;
        let cols = self.size.cols;

        if self.cursor.pending_wrap {
            self.wrap_line();
        }
        if self.cursor.x + width > cols {
            if self.modes.autowrap {
                self.write_cell(
                    cols - 1,
                    Cell {
                        flags: flag::WRAP_SPACER,
                        ..Cell::BLANK
                    },
                );
                self.wrap_line();
            } else {
                self.cursor.x = cols - width;
            }
        }
        if self.modes.insert {
            self.insert_blank(width);
        }

        let x = self.cursor.x;
        let cell = Cell {
            ch: c,
            ..self.cursor.pen
        };
        if width == 2 {
            self.write_cell(
                x,
                Cell {
                    flags: cell.flags | flag::WIDE,
                    ..cell
                },
            );
            self.write_cell(
                x + 1,
                Cell {
                    ch: ' ',
                    flags: cell.flags | flag::SPACER,
                    ..cell
                },
            );
        } else {
            self.write_cell(x, cell);
        }

        if x + width < cols {
            self.cursor.x = x + width;
        } else {
            self.cursor.x = cols - 1;
            self.cursor.pending_wrap = self.modes.autowrap;
        }
    }

    /// Writes one cell, blanking the other half of any wide character it cuts.
    fn write_cell(&mut self, x: usize, cell: Cell) {
        let row = &mut self.grid[self.cursor.y];
        row.used = row.used.max(x + 1);
        let cells = &mut row.cells;
        let old = cells[x];
        if old.has(flag::WIDE | flag::SPACER) {
            if old.has(flag::SPACER) && !cell.has(flag::SPACER) && x > 0 {
                cells[x - 1].ch = ' ';
                cells[x - 1].flags &= !flag::WIDE;
            }
            if old.has(flag::WIDE)
                && let Some(next) = cells.get_mut(x + 1)
            {
                next.flags &= !flag::SPACER;
            }
        }
        cells[x] = cell;
    }

    fn wrap_line(&mut self) {
        self.grid[self.cursor.y].wrapped = true;
        self.cursor.x = 0;
        self.cursor.pending_wrap = false;
        self.index();
    }

    // ---- Cursor movement ----

    /// Moves to a position given relative to the origin set by origin mode.
    fn goto(&mut self, x: usize, y: usize) {
        let (min, max) = if self.modes.origin {
            (self.top, self.bottom)
        } else {
            (0, self.size.rows - 1)
        };
        self.cursor.y = y.saturating_add(min).min(max);
        self.goto_col(x);
    }

    fn goto_col(&mut self, x: usize) {
        self.cursor.x = x.min(self.size.cols - 1);
        self.cursor.pending_wrap = false;
    }

    fn move_up(&mut self, n: usize) {
        let min = if self.cursor.y >= self.top {
            self.top
        } else {
            0
        };
        self.cursor.y = self.cursor.y.saturating_sub(n).max(min);
        self.cursor.pending_wrap = false;
    }

    fn move_down(&mut self, n: usize) {
        let max = if self.cursor.y <= self.bottom {
            self.bottom
        } else {
            self.size.rows - 1
        };
        self.cursor.y = self.cursor.y.saturating_add(n).min(max);
        self.cursor.pending_wrap = false;
    }

    /// Moves down a line, scrolling at the bottom of the region.
    fn index(&mut self) {
        if self.cursor.y == self.bottom {
            self.scroll_up(self.top, 1);
        } else if self.cursor.y + 1 < self.size.rows {
            self.cursor.y += 1;
        }
        self.cursor.pending_wrap = false;
    }

    fn reverse_index(&mut self) {
        if self.cursor.y == self.top {
            self.scroll_down(self.top, 1);
        } else {
            self.cursor.y = self.cursor.y.saturating_sub(1);
        }
        self.cursor.pending_wrap = false;
    }

    fn tab(&mut self, n: usize) {
        for _ in 0..n.min(self.size.cols) {
            let next = (self.cursor.x + 1..self.size.cols).find(|&x| self.tabs[x]);
            self.goto_col(next.unwrap_or(self.size.cols - 1));
        }
    }

    fn back_tab(&mut self, n: usize) {
        for _ in 0..n.min(self.size.cols) {
            let prev = (0..self.cursor.x).rev().find(|&x| self.tabs[x]);
            self.goto_col(prev.unwrap_or(0));
        }
    }

    fn save_cursor(&mut self) {
        self.cursor.origin = self.modes.origin;
        self.saved[self.alt as usize] = self.cursor;
    }

    fn restore_cursor(&mut self) {
        self.cursor = self.saved[self.alt as usize];
        self.modes.origin = self.cursor.origin;
    }

    // ---- Scrolling and erasing ----

    /// An erased cell, which keeps the current background colour.
    fn erased(&self) -> Cell {
        Cell {
            bg: self.cursor.pen.bg,
            ..Cell::BLANK
        }
    }

    fn clear_rows(&mut self, from: usize, to: usize) {
        let blank = self.erased();
        for row in &mut self.grid[from..to] {
            row.fill(0, row.cells.len(), blank);
            row.wrapped = false;
        }
    }

    /// Scrolls the lines from `top` to the bottom of the region up by `n`.
    fn scroll_up(&mut self, top: usize, n: usize) {
        let n = n.min(self.bottom + 1 - top);
        if n == 0 {
            return;
        }
        if top == 0 && !self.alt {
            for y in 0..n {
                self.push_history(y);
            }
        }
        self.grid[top..=self.bottom].rotate_left(n);
        self.clear_rows(self.bottom + 1 - n, self.bottom + 1);
    }

    fn push_history(&mut self, y: usize) {
        if self.history_limit == 0 {
            return;
        }
        // Reuse the oldest line's memory once the scrollback is full.
        let mut old = if self.history.len() >= self.history_limit {
            self.history.pop_front().unwrap_or_default()
        } else {
            Row::default()
        };
        let row = &self.grid[y];
        let len = if row.wrapped {
            row.cells.len()
        } else {
            row.occupied()
        };
        // Rounded up, so that lines of similar length can take turns.
        let room = len.next_multiple_of(16);
        old.cells.clear();
        if old.cells.capacity() < len || old.cells.capacity() > 2 * room + 32 {
            old.cells = Vec::with_capacity(room);
        }
        old.cells.extend_from_slice(&row.cells[..len]);
        old.wrapped = row.wrapped;
        old.used = len;
        self.history.push_back(old);
        // Keep the view still while output arrives below it.
        if self.view > 0 {
            self.view = (self.view + 1).min(self.history.len());
        }
    }

    fn scroll_down(&mut self, top: usize, n: usize) {
        let n = n.min(self.bottom + 1 - top);
        self.grid[top..=self.bottom].rotate_right(n);
        self.clear_rows(top, top + n);
    }

    fn insert_lines(&mut self, n: usize) {
        if (self.top..=self.bottom).contains(&self.cursor.y) {
            self.scroll_down(self.cursor.y, n);
            self.goto_col(0);
        }
    }

    fn delete_lines(&mut self, n: usize) {
        let y = self.cursor.y;
        if (self.top..=self.bottom).contains(&y) {
            // Deleted lines are gone; they don't go to the scrollback.
            let n = n.min(self.bottom + 1 - y);
            self.grid[y..=self.bottom].rotate_left(n);
            self.clear_rows(self.bottom + 1 - n, self.bottom + 1);
            self.goto_col(0);
        }
    }

    fn insert_blank(&mut self, n: usize) {
        let (x, blank) = (self.cursor.x, self.erased());
        let row = &mut self.grid[self.cursor.y];
        row.used = row.cells.len();
        let cells = &mut row.cells;
        let n = n.min(cells.len() - x);
        cells[x..].rotate_right(n);
        cells[x..x + n].fill(blank);
        self.repair_wide();
    }

    fn delete_chars(&mut self, n: usize) {
        let (x, blank) = (self.cursor.x, self.erased());
        let row = &mut self.grid[self.cursor.y];
        let len = row.cells.len();
        row.used = len;
        let n = n.min(len - x);
        row.cells[x..].rotate_left(n);
        row.cells[len - n..].fill(blank);
        row.wrapped = false;
        self.repair_wide();
        self.cursor.pending_wrap = false;
    }

    fn erase_in_row(&mut self, from: usize, to: usize) {
        let blank = self.erased();
        let row = &mut self.grid[self.cursor.y];
        let to = to.min(row.cells.len());
        row.fill(from, to, blank);
        if to == row.cells.len() {
            row.wrapped = false;
        }
        self.repair_wide();
        self.cursor.pending_wrap = false;
    }

    /// Blanks halves of wide characters left behind on the cursor's row.
    fn repair_wide(&mut self) {
        let cells = &mut self.grid[self.cursor.y].cells;
        for x in 0..cells.len() {
            let broken = if cells[x].has(flag::WIDE) {
                !cells.get(x + 1).is_some_and(|c| c.has(flag::SPACER))
            } else {
                cells[x].has(flag::SPACER) && (x == 0 || !cells[x - 1].has(flag::WIDE))
            };
            if broken {
                cells[x].ch = ' ';
                cells[x].flags &= !(flag::WIDE | flag::SPACER);
            }
        }
    }

    fn erase_display(&mut self, mode: u16) {
        let (x, y, rows, cols) = (self.cursor.x, self.cursor.y, self.size.rows, self.size.cols);
        match mode {
            0 => {
                self.erase_in_row(x, cols);
                self.clear_rows(y + 1, rows);
            }
            1 => {
                self.clear_rows(0, y);
                self.erase_in_row(0, x + 1);
            }
            2 => self.clear_rows(0, rows),
            3 => {
                self.history = VecDeque::new();
                self.view = 0;
            }
            _ => {}
        }
        self.cursor.pending_wrap = false;
    }

    // ---- Screens and resets ----

    fn set_alt_screen(&mut self, on: bool) {
        if self.alt != on {
            std::mem::swap(&mut self.grid, &mut self.other);
            self.alt = on;
            self.view = 0;
        }
    }

    fn soft_reset(&mut self) {
        self.modes = Modes {
            bracketed_paste: self.modes.bracketed_paste,
            mouse: self.modes.mouse,
            mouse_sgr: self.modes.mouse_sgr,
            ..Modes::default()
        };
        self.top = 0;
        self.bottom = self.size.rows - 1;
        self.cursor.pen = Cell::BLANK;
        self.cursor.line_drawing = [false; 2];
        self.cursor.charset = 0;
        self.saved[self.alt as usize] = Cursor::default();
        self.cursor_shape = CursorShape::Block;
    }

    fn full_reset(&mut self) {
        self.set_alt_screen(false);
        self.soft_reset();
        self.modes = Modes::default();
        self.cursor = Cursor::default();
        self.saved = [Cursor::default(); 2];
        self.erase_display(2);
        self.erase_display(3);
        self.other = vec![Row::new(self.size.cols); self.size.rows];
        self.tabs = default_tabs(self.size.cols);
        self.palette = self.theme.clone();
        self.set_sync(false);
    }

    fn set_title(&mut self, title: String) {
        self.title_changed |= self.title != title;
        self.title = title;
    }
}

fn default_tabs(cols: usize) -> Vec<bool> {
    (0..cols).map(|x| x % 8 == 0).collect()
}

/// The DEC special graphics set, used for borders by older programs.
fn line_drawing(c: char) -> char {
    const SET: [char; 31] = [
        '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─',
        '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
    ];
    match c {
        '_' => ' ',
        '`'..='~' => SET[c as usize - '`' as usize],
        _ => c,
    }
}
