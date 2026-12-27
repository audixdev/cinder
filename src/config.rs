//! Built-in settings. Loading them from files comes with the config milestone.

use crate::color::{Palette, Rgb};

#[derive(Clone, Debug)]
pub struct Config {
    pub font_family: String,
    /// Font size in points.
    pub font_size: f32,
    /// Space around the grid, in logical pixels.
    pub padding: f32,
    /// Lines kept above the screen.
    pub scrollback: usize,
    /// Lines moved by one wheel notch.
    pub scroll_lines: usize,
    /// Value of `TERM` for the shell.
    pub term: String,
    pub palette: Palette,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            font_family: "monospace".into(),
            font_size: 11.0,
            padding: 6.0,
            scrollback: 10_000,
            scroll_lines: 3,
            term: "xterm-256color".into(),
            palette: Palette::new(
                Rgb::hex(0xe8dfd6),
                Rgb::hex(0x171412),
                Rgb::hex(0xff8a4c),
                [
                    0x2a2522, 0xe5534b, 0x8fb573, 0xe8b45a, 0x6c9fd4, 0xc58ac9, 0x6fb8b0, 0xcfc4b9,
                    0x6b615a, 0xff7a6e, 0xa9d08a, 0xffcc73, 0x8bbcf0, 0xdea6e2, 0x8ad3ca, 0xf7efe7,
                ]
                .map(Rgb::hex),
            ),
        }
    }
}
