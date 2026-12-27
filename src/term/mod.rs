//! Terminal state: the screen, the scrollback and the modes programs can set.
//! `parser.rs` turns escape sequences into calls on this.

pub mod cell;
pub mod graphics;
pub mod links;
mod parser;
mod resize;
pub mod selection;
mod stream;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::color::Palette;
use crate::config::Config;
use cell::{Cell, Extra, Row, flag};
use graphics::{Graphics, Picture};
use links::LinkHit;
use resize::Pos;
use selection::Selection;
pub use stream::Stream;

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
    /// Report the mouse in pixels rather than cells.
    pub mouse_pixels: bool,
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
            mouse_pixels: false,
        }
    }
}

#[derive(Clone, Debug)]
struct Cursor {
    x: usize,
    y: usize,
    /// The last column was just written; the next character goes on a new line.
    pending_wrap: bool,
    /// Colours and attributes for new text. Its `ch` is always a space.
    pen: Cell,
    /// The link and underline colour for new text, if any.
    extra: Option<Box<Extra>>,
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
            extra: None,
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
    /// Extras of the cells that have them, by index into `cells`.
    pub extras: Vec<(usize, Extra)>,
    pub cursor: Option<(usize, usize)>,
    /// Shape and blinking the program asked for.
    pub cursor_shape: Option<CursorShape>,
    pub cursor_blink: Option<bool>,
    pub palette: Option<Palette>,
    pub reverse_video: bool,
    pub pictures: Vec<Picture>,
    /// Images that must stay on the GPU, even if they are not in view.
    pub images: Vec<u64>,
}

impl Frame {
    /// Writes over what is on screen, one character a cell and wide ones two.
    /// Returns the column after the text.
    pub fn overlay(&mut self, x: usize, y: usize, text: &str, style: Cell) -> usize {
        let start = x;
        let mut x = x;
        for ch in text.chars() {
            let width = ch.width().unwrap_or(0);
            if width == 0 || y >= self.rows || x + width > self.cols {
                continue;
            }
            let at = y * self.cols + x;
            self.cells[at] = Cell { ch, ..style };
            if width == 2 {
                self.cells[at].flags |= flag::WIDE;
                self.cells[at + 1] = Cell { ch: ' ', ..style };
                self.cells[at + 1].flags |= flag::SPACER;
            }
            x += width;
        }
        let covered = y * self.cols + start..y * self.cols + x;
        self.extras.retain(|(i, _)| !covered.contains(i));
        x
    }
}

/// Things that happened which concern the window rather than the screen.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Events {
    pub title: Option<String>,
    pub bell: bool,
    /// Text for the clipboard, or for the primary selection if true.
    pub copy: Vec<(bool, String)>,
    /// The program asks for the clipboard (or primary) contents.
    pub paste_request: Option<bool>,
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
    /// Number of the line at the top of the screen, counted from the first ever.
    scrolled: i64,
    cursor: Cursor,
    /// Saved cursors of the primary and alternate screens.
    saved: [Cursor; 2],
    /// Scroll region, inclusive.
    top: usize,
    bottom: usize,
    tabs: Vec<bool>,
    modes: Modes,
    cursor_shape: Option<CursorShape>,
    cursor_blink: Option<bool>,
    last_char: char,
    theme: Palette,
    palette: Palette,
    title: String,
    events: Events,
    graphics: Graphics,
    selection: Option<Selection>,
    word_separators: String,
    /// The link to highlight.
    hover: Option<LinkHit>,
    /// Lets the stream know that `vte` finished a sequence.
    sequence_done: bool,
    /// A device control string being received: its kind and contents.
    dcs: Option<(u8, Vec<u8>)>,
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
            history_limit: config.scrollback.lines,
            view: 0,
            scrolled: 0,
            cursor: Cursor::default(),
            saved: Default::default(),
            top: 0,
            bottom: size.rows - 1,
            tabs: default_tabs(size.cols),
            modes: Modes::default(),
            cursor_shape: None,
            cursor_blink: None,
            last_char: ' ',
            theme: config.palette.clone(),
            palette: config.palette.clone(),
            title: String::new(),
            events: Events::default(),
            graphics: Graphics::default(),
            selection: None,
            word_separators: config.mouse.word_separators.clone(),
            hover: None,
            sequence_done: false,
            dcs: None,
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

    pub fn take_events(&mut self) -> Events {
        std::mem::take(&mut self.events)
    }

    pub fn has_events(&self) -> bool {
        self.events != Events::default()
    }

    pub fn graphics(&mut self) -> &mut Graphics {
        &mut self.graphics
    }

    /// Applies settings that changed while running.
    pub fn configure(&mut self, config: &Config) {
        // Colours a program set itself are left alone.
        let (old, new) = (&self.theme, &config.palette);
        let swap = |now: &mut crate::color::Rgb, old, new| {
            if *now == old {
                *now = new;
            }
        };
        swap(&mut self.palette.fg, old.fg, new.fg);
        swap(&mut self.palette.bg, old.bg, new.bg);
        swap(&mut self.palette.cursor, old.cursor, new.cursor);
        for i in 0..256 {
            swap(&mut self.palette.indexed[i], old.indexed[i], new.indexed[i]);
        }
        self.palette.cursor_text = new.cursor_text;
        self.palette.selection_bg = new.selection_bg;
        self.palette.selection_fg = new.selection_fg;
        self.theme = new.clone();

        self.word_separators
            .clone_from(&config.mouse.word_separators);
        self.history_limit = config.scrollback.lines;
        let excess = self.history.len().saturating_sub(self.history_limit);
        self.history.drain(..excess);
        self.history.shrink_to(self.history_limit);
        self.view = self.view.min(self.history.len());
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

    /// Highlights a link; returns whether anything changed.
    pub fn set_hover(&mut self, hover: Option<LinkHit>) -> bool {
        let changed = self.hover != hover;
        self.hover = hover;
        changed
    }

    /// Where the highlighted link leads.
    pub fn hovered(&self) -> Option<&str> {
        self.hover.as_ref().map(|h| h.uri.as_str())
    }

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
        let cols = self.size.cols;
        frame.cols = cols;
        frame.rows = self.size.rows;
        frame.cells.clear();
        frame.extras.clear();
        for y in 0..self.size.rows {
            let row = self.view_row(y);
            if !row.extras.is_empty() {
                let start = frame.cells.len();
                let extras = row.cells.iter().enumerate();
                frame
                    .extras
                    .extend(extras.filter_map(|(x, c)| Some((start + x, row.extra(c)?.clone()))));
            }
            frame.cells.extend_from_slice(&row.cells);
            frame.cells.resize((y + 1) * cols, Cell::BLANK);
        }

        let top = self.scrolled - self.view as i64;
        let mut mark = |line: i64, from: usize, to: usize, set: &dyn Fn(&mut Cell)| {
            if let Ok(y) = usize::try_from(line - top)
                && y < self.size.rows
            {
                frame.cells[y * cols + from.min(cols)..y * cols + to.min(cols)]
                    .iter_mut()
                    .for_each(set);
            }
        };
        if let Some((start, end)) = self.selected_span() {
            let last = end.0.min(top + self.size.rows as i64);
            for line in start.0.max(top)..=last {
                let from = if line == start.0 { start.1 } else { 0 };
                let to = if line == end.0 { end.1 } else { cols };
                if from < to {
                    mark(line, from, to, &|c| c.flags |= flag::SELECTED);
                }
            }
        }
        for &(line, from, to) in self.hover.iter().flat_map(|h| &h.cells) {
            mark(line, from, to, &|c| {
                c.flags = c.flags & !flag::UNDERLINE | 1 << flag::UNDERLINE_SHIFT;
            });
        }

        let y = self.cursor.y + self.view;
        let visible = self.modes.show_cursor && y < self.size.rows;
        frame.cursor = visible.then_some((self.cursor.x, y));
        frame.cursor_shape = self.cursor_shape;
        frame.cursor_blink = self.cursor_blink;
        if frame.palette.as_ref() != Some(&self.palette) {
            frame.palette = Some(self.palette.clone());
        }
        frame.reverse_video = self.modes.reverse_video;
        frame.pictures = self.pictures();
        frame.images.clear();
        frame.images.extend(self.graphics.uids());
    }

    /// Visible text with trailing blanks removed, one line per row.
    pub fn visible_text(&self) -> String {
        let mut out = String::new();
        for y in 0..self.size.rows {
            let row = self.view_row(y);
            for cell in &row.cells[..row.occupied()] {
                row.push_text(cell, &mut out);
            }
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
        let old_history = self.history.len() as i64;
        let flowed = resize::reflow(
            &mut self.history,
            primary,
            old,
            cols,
            rows,
            self.history_limit,
        );
        let new = flowed.cursor;
        (cursor.x, cursor.y, cursor.pending_wrap) = (new.x, new.y, new.pending_wrap);
        let scrolled = self.scrolled;
        self.graphics.relocate(|line| {
            let row = usize::try_from(line - scrolled + old_history).ok()?;
            Some(scrolled + *flowed.moved.get(row)? as i64)
        });
        self.selection = None;
        self.hover = None;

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

    /// Writes a run of plain ASCII, a line's worth at a time.
    fn print_ascii(&mut self, mut run: &[u8]) {
        while let Some(&last) = run.last() {
            if self.modes.insert || self.cursor.line_drawing[self.cursor.charset] {
                run.iter().for_each(|b| self.put_char(*b as char));
                return;
            }
            if self.cursor.pending_wrap {
                self.wrap_line();
            }
            if self.selection.is_some() {
                self.touch(self.cursor.y, self.cursor.y);
            }
            let cols = self.size.cols;
            let x = self.cursor.x;
            let n = run.len().min(cols - x);
            let row = &mut self.grid[self.cursor.y];
            let mut pen = self.cursor.pen;
            if let Some(extra) = &self.cursor.extra {
                pen.extra = row.add_extra((**extra).clone());
            }
            // Wide characters cut in half at either end lose their other half.
            if row.cells[x].has(flag::SPACER) && x > 0 {
                row.cells[x - 1].ch = ' ';
                row.cells[x - 1].flags &= !flag::WIDE;
            }
            if row.cells[x + n - 1].has(flag::WIDE) && x + n < cols {
                row.cells[x + n].flags &= !flag::SPACER;
            }
            for (cell, b) in row.cells[x..x + n].iter_mut().zip(run) {
                *cell = Cell {
                    ch: *b as char,
                    ..pen
                };
            }
            row.used = row.used.max(x + n);
            self.last_char = last as char;
            run = &run[n..];
            if x + n < cols {
                self.cursor.x = x + n;
                return;
            }
            self.cursor.x = cols - 1;
            self.cursor.pending_wrap = self.modes.autowrap;
            if !self.modes.autowrap {
                // The rest piles up in the last column.
                if !run.is_empty() {
                    self.grid[self.cursor.y].cells[cols - 1].ch = last as char;
                }
                return;
            }
        }
    }

    fn put_char(&mut self, c: char) {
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
        if self.join(c, width) || width == 0 || width > self.size.cols {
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
        if self.selection.is_some() {
            self.touch(self.cursor.y, self.cursor.y);
        }

        let x = self.cursor.x;
        let mut cell = Cell {
            ch: c,
            ..self.cursor.pen
        };
        if let Some(extra) = &self.cursor.extra {
            cell.extra = self.grid[self.cursor.y].add_extra((**extra).clone());
        }
        let wide = Cell {
            flags: cell.flags | flag::WIDE,
            ..cell
        };
        let spacer = Cell {
            ch: ' ',
            flags: cell.flags | flag::SPACER,
            ..cell
        };
        // Usually no wide character is cut in half, which saves some care.
        let row = &mut self.grid[self.cursor.y];
        match &mut row.cells[x..x + width] {
            [a] if !a.has(flag::WIDE | flag::SPACER) => {
                *a = cell;
                row.used = row.used.max(x + 1);
            }
            [a, b] if !(a.has(flag::WIDE | flag::SPACER) || b.has(flag::WIDE | flag::SPACER)) => {
                (*a, *b) = (wide, spacer);
                row.used = row.used.max(x + 2);
            }
            [_] => self.write_cell(x, cell),
            _ => {
                self.write_cell(x, wide);
                self.write_cell(x + 1, spacer);
            }
        }
        self.advance_to(x + width);
    }

    fn advance_to(&mut self, x: usize) {
        let cols = self.size.cols;
        self.cursor.x = x.min(cols - 1);
        self.cursor.pending_wrap = x >= cols && self.modes.autowrap;
    }

    /// Adds a character to the one before it if they form one symbol, such as a
    /// letter and its accent or the parts of a family emoji.
    #[inline]
    fn join(&mut self, c: char, width: usize) -> bool {
        // By far the most common case: an ordinary character after another.
        let before = self
            .cursor
            .x
            .saturating_sub(!self.cursor.pending_wrap as usize);
        let extra = self.grid[self.cursor.y].cells[before].extra;
        if width != 0 && extra == 0 && c < '\u{1f1e6}' {
            return false;
        }
        self.join_slow(c, width)
    }

    fn join_slow(&mut self, c: char, width: usize) -> bool {
        const JOINER: char = '\u{200d}';
        const EMOJI_STYLE: char = '\u{fe0f}';
        let is_flag = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
        let is_skin_tone = ('\u{1f3fb}'..='\u{1f3ff}').contains(&c);

        let row = &self.grid[self.cursor.y];
        let mut x = match (self.cursor.pending_wrap, self.cursor.x) {
            (true, x) => x,
            (false, 0) => return width == 0,
            (false, x) => x - 1,
        };
        if x > 0 && row.cells[x].has(flag::SPACER) {
            x -= 1;
        }
        let cell = row.cells[x];
        if width != 0 && cell.extra == 0 && !is_skin_tone && !is_flag(c) {
            return false;
        }
        let extra = row.extra(&cell);
        let joined = extra.map_or("", |e| e.joined.as_str());
        let joins = if width == 0 {
            // Invisible formatting characters have nothing to add.
            !matches!(c, '\u{ad}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}' | '\u{feff}')
        } else {
            joined.ends_with(JOINER)
                || (is_skin_tone && cell.has(flag::WIDE))
                || (is_flag(c) && is_flag(cell.ch) && joined.is_empty())
        };
        // The limit keeps hostile text from piling up accents without end.
        if !joins || joined.len() > 64 {
            return width == 0;
        }
        let mut extra = extra.cloned().unwrap_or_default();
        extra.joined.push(c);

        // An emoji style selector or a second flag letter makes it wide.
        let cols = self.size.cols;
        let widen = !cell.has(flag::WIDE)
            && x + 1 < cols
            && (is_flag(c)
                || c == EMOJI_STYLE && [cell.ch, c].iter().collect::<String>().width() == 2);
        self.touch(self.cursor.y, self.cursor.y);
        let row = &mut self.grid[self.cursor.y];
        let index = row.add_extra(extra);
        row.cells[x].extra = index;
        row.used = row.used.max(x + 1);
        if widen {
            let cell = row.cells[x];
            self.write_cell(
                x + 1,
                Cell {
                    ch: ' ',
                    flags: cell.flags | flag::SPACER,
                    ..cell
                },
            );
            self.grid[self.cursor.y].cells[x].flags |= flag::WIDE;
            self.advance_to(x + 2);
        }
        true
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
        self.saved[self.alt as usize] = self.cursor.clone();
    }

    fn restore_cursor(&mut self) {
        self.cursor = self.saved[self.alt as usize].clone();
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
        if from < to && self.selection.is_some() {
            self.touch(from, to - 1);
        }
        let blank = self.erased();
        for row in &mut self.grid[from..to] {
            row.clear(blank);
        }
    }

    /// Scrolls the lines from `top` to the bottom of the region up by `n`.
    fn scroll_up(&mut self, top: usize, n: usize) {
        let n = n.min(self.bottom + 1 - top);
        if n == 0 {
            return;
        }
        let bottom = self.bottom;
        if top == 0 && !self.alt {
            for y in 0..n {
                self.push_history(y);
            }
            // Lines keep their numbers as they move up, except for those below
            // the region, which stay in place.
            if bottom + 1 < self.size.rows {
                self.touch(bottom + 1, self.size.rows - 1);
                let first = self.scrolled + bottom as i64 + 1;
                self.graphics
                    .scroll(false, first, i64::MAX / 2, n as i64, self.size);
            }
            self.scrolled += n as i64;
            if !self.graphics.is_empty() {
                let oldest = self.scrolled - self.history.len() as i64;
                self.graphics
                    .erase(false, i64::MIN / 2, oldest - 1, self.size);
            }
        } else {
            self.scroll_region(top, -(n as i64));
        }
        self.grid[top..=self.bottom].rotate_left(n);
        self.clear_rows(self.bottom + 1 - n, self.bottom + 1);
    }

    /// Moves what is attached to lines that scroll without leaving the screen.
    fn scroll_region(&mut self, top: usize, by: i64) {
        self.touch(top, self.bottom);
        let (from, to) = (
            self.scrolled + top as i64,
            self.scrolled + self.bottom as i64,
        );
        self.graphics.scroll(self.alt, from, to, by, self.size);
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
        old.extras.clone_from(&row.extras);
        self.history.push_back(old);
        // Keep the view still while output arrives below it.
        if self.view > 0 {
            self.view = (self.view + 1).min(self.history.len());
        }
    }

    fn scroll_down(&mut self, top: usize, n: usize) {
        let n = n.min(self.bottom + 1 - top);
        self.scroll_region(top, n as i64);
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
            self.scroll_region(y, -(n as i64));
            self.grid[y..=self.bottom].rotate_left(n);
            self.clear_rows(self.bottom + 1 - n, self.bottom + 1);
            self.goto_col(0);
        }
    }

    fn insert_blank(&mut self, n: usize) {
        self.touch(self.cursor.y, self.cursor.y);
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
        self.touch(self.cursor.y, self.cursor.y);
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
        self.touch(self.cursor.y, self.cursor.y);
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
            2 => {
                self.clear_rows(0, rows);
                let bottom = self.scrolled + rows as i64;
                self.graphics
                    .erase(self.alt, self.scrolled, bottom, self.size);
            }
            3 => {
                self.graphics
                    .erase(false, i64::MIN / 2, self.scrolled - 1, self.size);
                self.selection = None;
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
            self.selection = None;
            self.hover = None;
        }
    }

    fn soft_reset(&mut self) {
        self.modes = Modes {
            bracketed_paste: self.modes.bracketed_paste,
            mouse: self.modes.mouse,
            mouse_sgr: self.modes.mouse_sgr,
            mouse_pixels: self.modes.mouse_pixels,
            ..Modes::default()
        };
        self.top = 0;
        self.bottom = self.size.rows - 1;
        self.cursor.pen = Cell::BLANK;
        self.cursor.extra = None;
        self.cursor.line_drawing = [false; 2];
        self.cursor.charset = 0;
        self.saved[self.alt as usize] = Cursor::default();
        self.cursor_shape = None;
        self.cursor_blink = None;
    }

    fn full_reset(&mut self) {
        self.set_alt_screen(false);
        self.soft_reset();
        self.modes = Modes::default();
        self.cursor = Cursor::default();
        self.saved = Default::default();
        self.erase_display(2);
        self.erase_display(3);
        self.graphics = Graphics::default();
        self.other = vec![Row::new(self.size.cols); self.size.rows];
        self.tabs = default_tabs(self.size.cols);
        self.palette = self.theme.clone();
        self.set_sync(false);
    }

    fn set_title(&mut self, title: String) {
        if self.title != title {
            self.title.clone_from(&title);
            self.events.title = Some(title);
        }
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
