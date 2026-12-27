//! Escape sequence handling, on top of the `vte` tokenizer.

use vte::{Params, ParamsIter, Perform};

use super::cell::{Cell, Color, flag};
use super::{CursorShape, Term};
use crate::color::Rgb;

/// Limits the title a program can make us keep and pass to the compositor.
const MAX_TITLE: usize = 1024;

impl Perform for Term {
    fn print(&mut self, c: char) {
        self.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.bell = true,
            0x08 => self.goto_col(self.cursor.x.saturating_sub(1)),
            b'\t' => self.tab(1),
            b'\n' | 0x0b | 0x0c => {
                self.index();
                if self.modes.newline {
                    self.goto_col(0);
                }
            }
            b'\r' => self.goto_col(0),
            0x0e => self.cursor.charset = 1,
            0x0f => self.cursor.charset = 0,
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if ignore {
            return;
        }
        match (intermediates, byte) {
            ([], b'7') => self.save_cursor(),
            ([], b'8') => self.restore_cursor(),
            ([], b'D') => self.index(),
            ([], b'E') => {
                self.index();
                self.goto_col(0);
            }
            ([], b'H') => self.tabs[self.cursor.x] = true,
            ([], b'M') => self.reverse_index(),
            ([], b'Z') => self.reply("\x1b[?62;22c"),
            ([], b'c') => self.full_reset(),
            ([], b'=') => self.modes.app_keypad = true,
            ([], b'>') => self.modes.app_keypad = false,
            ([b'('], set) => self.cursor.line_drawing[0] = set == b'0',
            ([b')'], set) => self.cursor.line_drawing[1] = set == b'0',
            ([b'#'], b'8') => {
                for row in &mut self.grid {
                    row.fill(
                        0,
                        row.cells.len(),
                        Cell {
                            ch: 'E',
                            ..Cell::BLANK
                        },
                    );
                    row.wrapped = false;
                }
                self.top = 0;
                self.bottom = self.size.rows - 1;
                self.goto(0, 0);
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        let raw = |i: usize| params.iter().nth(i).map_or(0, |p| p[0]);
        // Most sequences treat a missing or zero count as one.
        let count = |i: usize| raw(i).max(1) as usize;
        let (n, cols) = (count(0), self.size.cols);

        match (intermediates, action) {
            ([], '@') => {
                self.insert_blank(n);
                self.cursor.pending_wrap = false;
            }
            ([], 'A') => self.move_up(n),
            ([], 'B' | 'e') => self.move_down(n),
            ([], 'C' | 'a') => self.goto_col(self.cursor.x + n),
            ([], 'D') => self.goto_col(self.cursor.x.saturating_sub(n)),
            ([], 'E') => {
                self.move_down(n);
                self.goto_col(0);
            }
            ([], 'F') => {
                self.move_up(n);
                self.goto_col(0);
            }
            ([], 'G' | '`') => self.goto_col(n - 1),
            ([], 'H' | 'f') => self.goto(count(1) - 1, n - 1),
            ([], 'I') => self.tab(n),
            ([] | [b'?'], 'J') => self.erase_display(raw(0)),
            ([] | [b'?'], 'K') => match raw(0) {
                0 => self.erase_in_row(self.cursor.x, cols),
                1 => self.erase_in_row(0, self.cursor.x + 1),
                2 => self.erase_in_row(0, cols),
                _ => {}
            },
            ([], 'L') => self.insert_lines(n),
            ([], 'M') => self.delete_lines(n),
            ([], 'P') => self.delete_chars(n),
            ([], 'S') => self.scroll_up(self.top, n),
            ([], 'T') if params.len() <= 1 => self.scroll_down(self.top, n),
            ([], 'X') => self.erase_in_row(self.cursor.x, self.cursor.x + n),
            ([], 'Z') => self.back_tab(n),
            ([], 'b') => {
                for _ in 0..n.min(cols * self.size.rows) {
                    self.put_char(self.last_char);
                }
            }
            ([], 'c') if raw(0) == 0 => self.reply("\x1b[?62;22c"),
            ([b'>'], 'c') if raw(0) == 0 => self.reply("\x1b[>1;1;0c"),
            ([], 'd') => self.goto(self.cursor.x, n - 1),
            ([], 'g') => match raw(0) {
                0 => self.tabs[self.cursor.x] = false,
                3 => self.tabs.fill(false),
                _ => {}
            },
            ([], 'h' | 'l') => {
                for p in params {
                    match p[0] {
                        4 => self.modes.insert = action == 'h',
                        20 => self.modes.newline = action == 'h',
                        _ => {}
                    }
                }
            }
            ([b'?'], 'h' | 'l') => {
                for p in params {
                    self.set_private_mode(p[0], action == 'h');
                }
            }
            ([], 'm') => self.set_attributes(params),
            ([], 'n') => match raw(0) {
                5 => self.reply("\x1b[0n"),
                6 => self.report_cursor(""),
                _ => {}
            },
            ([b'?'], 'n') if raw(0) == 6 => self.report_cursor("?"),
            ([b'!'], 'p') => self.soft_reset(),
            ([b'$'], 'p') => {
                let state = match raw(0) {
                    4 => mode_state(self.modes.insert),
                    20 => mode_state(self.modes.newline),
                    _ => 0,
                };
                self.reply(&format!("\x1b[{};{state}$y", raw(0)));
            }
            ([b'?', b'$'], 'p') => {
                let state = self.private_mode_state(raw(0));
                self.reply(&format!("\x1b[?{};{state}$y", raw(0)));
            }
            ([b'>'], 'q') if raw(0) == 0 => {
                self.reply(concat!(
                    "\x1bP>|cinder ",
                    env!("CARGO_PKG_VERSION"),
                    "\x1b\\"
                ));
            }
            ([b' '], 'q') => {
                self.cursor_shape = match raw(0) {
                    3 | 4 => CursorShape::Underline,
                    5 | 6 => CursorShape::Bar,
                    _ => CursorShape::Block,
                }
            }
            ([], 'r') => {
                let bottom = match raw(1) as usize {
                    0 => self.size.rows,
                    b => b.min(self.size.rows),
                };
                if n < bottom {
                    self.top = n - 1;
                    self.bottom = bottom - 1;
                    self.goto(0, 0);
                }
            }
            ([], 's') => self.save_cursor(),
            ([], 'u') => self.restore_cursor(),
            ([], 't') => {
                let s = self.size;
                match raw(0) {
                    14 => self.reply(&format!(
                        "\x1b[4;{};{}t",
                        s.rows * s.cell_h,
                        s.cols * s.cell_w
                    )),
                    16 => self.reply(&format!("\x1b[6;{};{}t", s.cell_h, s.cell_w)),
                    18 => self.reply(&format!("\x1b[8;{};{}t", s.rows, s.cols)),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        let text = |i: usize| params.get(i).and_then(|p| std::str::from_utf8(p).ok());
        let Some(command) = text(0) else { return };
        let end = if bell_terminated { "\x07" } else { "\x1b\\" };
        match command {
            "0" | "2" => {
                let title = String::from_utf8_lossy(&params[1..].join(&b';')).into_owned();
                let title = title
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_TITLE)
                    .collect();
                self.set_title(title);
            }
            "4" => {
                for pair in params[1..].as_chunks::<2>().0 {
                    let index = std::str::from_utf8(pair[0])
                        .ok()
                        .and_then(|s| s.parse::<u8>().ok());
                    let (Some(i), Ok(spec)) = (index, std::str::from_utf8(pair[1])) else {
                        continue;
                    };
                    if spec == "?" {
                        let c = self.palette.indexed[i as usize].to_x11();
                        self.reply(&format!("\x1b]4;{i};{c}{end}"));
                    } else if let Some(c) = Rgb::parse(spec) {
                        self.palette.indexed[i as usize] = c;
                    }
                }
            }
            "10" | "11" | "12" => {
                // Extra parameters apply to the colours that follow.
                let first: usize = command.parse().unwrap_or(10);
                for (i, which) in (first..=12).enumerate() {
                    let Some(spec) = text(i + 1) else { break };
                    let color = match which {
                        10 => &mut self.palette.fg,
                        11 => &mut self.palette.bg,
                        _ => &mut self.palette.cursor,
                    };
                    if spec == "?" {
                        let c = color.to_x11();
                        self.reply(&format!("\x1b]{which};{c}{end}"));
                    } else if let Some(c) = Rgb::parse(spec) {
                        *color = c;
                    }
                }
            }
            "104" => {
                if params.len() < 2 || params[1].is_empty() {
                    self.palette.indexed = self.theme.indexed;
                }
                for i in 1..params.len() {
                    if let Some(c) = text(i).and_then(|s| s.parse::<u8>().ok()) {
                        self.palette.indexed[c as usize] = self.theme.indexed[c as usize];
                    }
                }
            }
            "110" => self.palette.fg = self.theme.fg,
            "111" => self.palette.bg = self.theme.bg,
            "112" => self.palette.cursor = self.theme.cursor,
            _ => {}
        }
    }
}

impl Term {
    fn reply(&mut self, s: &str) {
        self.replies.extend_from_slice(s.as_bytes());
    }

    fn report_cursor(&mut self, prefix: &str) {
        let y = self.cursor.y
            - if self.modes.origin {
                self.top.min(self.cursor.y)
            } else {
                0
            };
        self.reply(&format!("\x1b[{prefix}{};{}R", y + 1, self.cursor.x + 1));
    }

    fn set_private_mode(&mut self, mode: u16, on: bool) {
        let m = &mut self.modes;
        match mode {
            1 => m.app_cursor = on,
            5 => m.reverse_video = on,
            6 => {
                m.origin = on;
                self.goto(0, 0);
            }
            7 => {
                m.autowrap = on;
                self.cursor.pending_wrap &= on;
            }
            25 => m.show_cursor = on,
            9 | 1000 | 1002 | 1003 => m.mouse = if on { mode } else { 0 },
            1004 => m.focus_events = on,
            1006 => m.mouse_sgr = on,
            1007 => m.alternate_scroll = on,
            2004 => m.bracketed_paste = on,
            2026 => self.set_sync(on),
            47 | 1047 => {
                if !on && self.alt {
                    self.erase_display(2);
                }
                self.set_alt_screen(on);
            }
            1048 if on => self.save_cursor(),
            1048 => self.restore_cursor(),
            1049 if on => {
                if !self.alt {
                    self.save_cursor();
                    self.set_alt_screen(true);
                }
                self.erase_display(2);
            }
            1049 if self.alt => {
                self.set_alt_screen(false);
                self.restore_cursor();
            }
            _ => {}
        }
    }

    /// Answer to a mode query: 0 unknown, 1 set, 2 reset.
    fn private_mode_state(&self, mode: u16) -> u8 {
        let m = &self.modes;
        mode_state(match mode {
            1 => m.app_cursor,
            5 => m.reverse_video,
            6 => m.origin,
            7 => m.autowrap,
            25 => m.show_cursor,
            9 | 1000 | 1002 | 1003 => m.mouse == mode,
            1004 => m.focus_events,
            1006 => m.mouse_sgr,
            1007 => m.alternate_scroll,
            2004 => m.bracketed_paste,
            2026 => self.sync_since.is_some(),
            47 | 1047 | 1049 => self.alt,
            _ => return 0,
        })
    }

    fn set_attributes(&mut self, params: &Params) {
        let pen = &mut self.cursor.pen;
        let mut iter = params.iter();
        while let Some(p) = iter.next() {
            match p[0] {
                0 => *pen = Cell::BLANK,
                1 => pen.flags |= flag::BOLD,
                2 => pen.flags |= flag::DIM,
                3 => pen.flags |= flag::ITALIC,
                4 => {
                    let style = p.get(1).copied().unwrap_or(1).min(5);
                    pen.flags = pen.flags & !flag::UNDERLINE | style << flag::UNDERLINE_SHIFT;
                }
                5 | 6 => pen.flags |= flag::BLINK,
                7 => pen.flags |= flag::REVERSE,
                8 => pen.flags |= flag::HIDDEN,
                9 => pen.flags |= flag::STRIKE,
                21 => pen.flags = pen.flags & !flag::UNDERLINE | 2 << flag::UNDERLINE_SHIFT,
                22 => pen.flags &= !(flag::BOLD | flag::DIM),
                23 => pen.flags &= !flag::ITALIC,
                24 => pen.flags &= !flag::UNDERLINE,
                25 => pen.flags &= !flag::BLINK,
                27 => pen.flags &= !flag::REVERSE,
                28 => pen.flags &= !flag::HIDDEN,
                29 => pen.flags &= !flag::STRIKE,
                c @ 30..=37 => pen.fg = Color::indexed(c as u8 - 30),
                38 => pen.fg = extended_color(p, &mut iter).unwrap_or(pen.fg),
                39 => pen.fg = Color::DEFAULT,
                c @ 40..=47 => pen.bg = Color::indexed(c as u8 - 40),
                48 => pen.bg = extended_color(p, &mut iter).unwrap_or(pen.bg),
                49 => pen.bg = Color::DEFAULT,
                // Underline colour: read past it, so its numbers aren't styles.
                58 => drop(extended_color(p, &mut iter)),
                c @ 90..=97 => pen.fg = Color::indexed(c as u8 - 82),
                c @ 100..=107 => pen.bg = Color::indexed(c as u8 - 92),
                _ => {}
            }
        }
    }
}

fn mode_state(on: bool) -> u8 {
    if on { 1 } else { 2 }
}

/// Reads `38;5;n`, `38;2;r;g;b` and their colon forms, where the RGB one may
/// carry an extra colour space field.
fn extended_color(p: &[u16], rest: &mut ParamsIter<'_>) -> Option<Color> {
    let byte = |v: u16| u8::try_from(v).ok();
    if p.len() > 1 {
        return match (p[1], &p[2..]) {
            (5, [n, ..]) => Some(Color::indexed(byte(*n)?)),
            (2, [r, g, b] | [_, r, g, b, ..]) => Some(Color::rgb(byte(*r)?, byte(*g)?, byte(*b)?)),
            _ => None,
        };
    }
    let mut next = || rest.next().map(|p| p[0]);
    match next()? {
        5 => Some(Color::indexed(byte(next()?)?)),
        2 => {
            let (r, g, b) = (next()?, next()?, next()?);
            Some(Color::rgb(byte(r)?, byte(g)?, byte(b)?))
        }
        _ => None,
    }
}
