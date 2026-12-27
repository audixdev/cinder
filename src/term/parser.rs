//! Escape sequence handling, on top of the `vte` tokenizer.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use vte::{Params, ParamsIter, Perform};

use super::cell::{Cell, Color, ColorKind, Extra, Link, flag};
use super::{Cursor, CursorShape, Term};
use crate::color::Rgb;

/// Limits the title a program can make us keep and pass to the compositor.
const MAX_TITLE: usize = 1024;
const MAX_DCS: usize = 4096;

impl Perform for Term {
    fn print(&mut self, c: char) {
        self.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.events.bell = true,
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

    fn terminated(&self) -> bool {
        self.sequence_done
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        self.sequence_done = true;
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
                    row.clear(Cell {
                        ch: 'E',
                        ..Cell::BLANK
                    });
                }
                self.top = 0;
                self.bottom = self.size.rows - 1;
                self.goto(0, 0);
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        self.sequence_done = true;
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
                let style = raw(0);
                self.cursor_shape = match style {
                    1 | 2 => Some(CursorShape::Block),
                    3 | 4 => Some(CursorShape::Underline),
                    5 | 6 => Some(CursorShape::Bar),
                    _ => None,
                };
                self.cursor_blink = (1..=6).contains(&style).then_some(style % 2 == 1);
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
        // Otherwise the backslash of the terminator is still to come.
        self.sequence_done = bell_terminated;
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
            "8" => {
                let id = text(1)
                    .unwrap_or_default()
                    .split(':')
                    .find_map(|p| p.strip_prefix("id="));
                let uri = params[2.min(params.len())..].join(&b';');
                let uri = String::from_utf8_lossy(&uri);
                let link = (!uri.is_empty() && uri.len() <= MAX_DCS).then(|| {
                    Arc::new(Link {
                        id: id.unwrap_or_default().into(),
                        uri: uri.into_owned(),
                    })
                });
                change_extra(&mut self.cursor.extra, |e| e.link = link);
            }
            "52" => {
                let primary = matches!(text(1), Some("p" | "s"));
                match params.get(2).copied() {
                    Some(b"?") => self.events.paste_request = Some(primary),
                    Some(data) => {
                        if let Ok(data) = BASE64.decode(data) {
                            let data = String::from_utf8_lossy(&data).into_owned();
                            self.events.copy.push((primary, data));
                        }
                    }
                    None => {}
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

    fn hook(&mut self, _: &Params, intermediates: &[u8], ignore: bool, action: char) {
        // Only requests for settings (DECRQSS) and terminfo (XTGETTCAP).
        self.dcs = match (intermediates, action) {
            ([kind @ (b'$' | b'+')], 'q') if !ignore => Some((*kind, Vec::new())),
            _ => None,
        };
    }

    fn put(&mut self, byte: u8) {
        if let Some((_, data)) = &mut self.dcs
            && data.len() < MAX_DCS
        {
            data.push(byte);
        }
    }

    fn unhook(&mut self) {
        match self.dcs.take() {
            Some((b'$', data)) => self.report_setting(&data),
            Some((_, data)) => {
                for name in data.split(|b| *b == b';') {
                    self.report_capability(name);
                }
            }
            None => {}
        }
    }
}

impl Term {
    pub(super) fn reply(&mut self, s: &str) {
        self.replies.extend_from_slice(s.as_bytes());
    }

    fn report_setting(&mut self, name: &[u8]) {
        let value = match name {
            b"m" => self.describe_attributes(),
            b"r" => format!("{};{}", self.top + 1, self.bottom + 1),
            b" q" => {
                let shape = match self.cursor_shape {
                    None => 0,
                    Some(CursorShape::Block) => 2,
                    Some(CursorShape::Underline) => 4,
                    Some(CursorShape::Bar) => 6,
                };
                let steady = self.cursor_blink != Some(true);
                format!(
                    "{}",
                    if steady || shape == 0 {
                        shape
                    } else {
                        shape - 1
                    }
                )
            }
            _ => return self.reply("\x1bP0$r\x1b\\"),
        };
        let name = String::from_utf8_lossy(name).into_owned();
        self.reply(&format!("\x1bP1$r{value}{name}\x1b\\"));
    }

    fn describe_attributes(&self) -> String {
        let pen = &self.cursor.pen;
        let mut out = String::from("0");
        for (flag, code) in [
            (flag::BOLD, "1"),
            (flag::DIM, "2"),
            (flag::ITALIC, "3"),
            (flag::BLINK, "5"),
            (flag::REVERSE, "7"),
            (flag::HIDDEN, "8"),
            (flag::STRIKE, "9"),
        ] {
            if pen.has(flag) {
                out += ";";
                out += code;
            }
        }
        if pen.underline() > 0 {
            out += &format!(";4:{}", pen.underline());
        }
        for (color, code) in [(pen.fg, 38), (pen.bg, 48)] {
            match color.kind() {
                ColorKind::Default => {}
                ColorKind::Indexed(i) => out += &format!(";{code}:5:{i}"),
                ColorKind::Rgb(r, g, b) => out += &format!(";{code}:2::{r}:{g}:{b}"),
            }
        }
        out
    }

    /// Answers a terminfo query; names and values travel in hexadecimal.
    fn report_capability(&mut self, name: &[u8]) {
        let decoded: Option<Vec<u8>> = name
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
            .collect();
        let value = match decoded.as_deref() {
            Some(b"TN" | b"name") => "xterm-cinder",
            Some(b"Co" | b"colors") => "256",
            Some(b"RGB") => "8/8/8",
            Some(b"Ms") => "\x1b]52;%p1%s;%p2%s\x07",
            Some(b"Smulx") => "\x1b[4:%p1%dm",
            Some(b"Ss") => "\x1b[%p1%d q",
            Some(b"Se") => "\x1b[0 q",
            Some(b"Tc" | b"Su") => "",
            _ => return self.reply("\x1bP0+r\x1b\\"),
        };
        let name = String::from_utf8_lossy(name).into_owned();
        let hex: String = value.bytes().map(|b| format!("{b:02X}")).collect();
        let equals = if hex.is_empty() { "" } else { "=" };
        self.reply(&format!("\x1bP1+r{name}{equals}{hex}\x1b\\"));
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
            12 => self.cursor_blink = Some(on),
            25 => m.show_cursor = on,
            9 | 1000 | 1002 | 1003 => m.mouse = if on { mode } else { 0 },
            1004 => m.focus_events = on,
            1006 => m.mouse_sgr = on,
            1016 => m.mouse_pixels = on,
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
        if mode == 2027 {
            // Joining characters into symbols can't be turned off.
            return 3;
        }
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
            1016 => m.mouse_pixels,
            12 => self.cursor_blink == Some(true),
            1007 => m.alternate_scroll,
            2004 => m.bracketed_paste,
            2026 => self.sync_since.is_some(),
            47 | 1047 | 1049 => self.alt,
            _ => return 0,
        })
    }

    fn set_attributes(&mut self, params: &Params) {
        let Cursor { pen, extra, .. } = &mut self.cursor;
        let mut iter = params.iter();
        while let Some(p) = iter.next() {
            match p[0] {
                0 => {
                    *pen = Cell::BLANK;
                    change_extra(extra, |e| e.underline = Color::DEFAULT);
                }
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
                58 => {
                    if let Some(color) = extended_color(p, &mut iter) {
                        change_extra(extra, |e| e.underline = color);
                    }
                }
                59 => change_extra(extra, |e| e.underline = Color::DEFAULT),
                c @ 90..=97 => pen.fg = Color::indexed(c as u8 - 82),
                c @ 100..=107 => pen.bg = Color::indexed(c as u8 - 92),
                _ => {}
            }
        }
    }
}

fn change_extra(extra: &mut Option<Box<Extra>>, change: impl FnOnce(&mut Extra)) {
    let mut new = extra.take().unwrap_or_default();
    change(&mut new);
    *extra = (*new != Extra::default()).then_some(new);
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
