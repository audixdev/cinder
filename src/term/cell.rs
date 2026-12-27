//! One character cell. Kept at 16 bytes, since scrollback stores many.

/// A colour as the program asked for it, resolved against the palette on draw.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Color(u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorKind {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl Color {
    pub const DEFAULT: Color = Color(0);

    pub const fn indexed(i: u8) -> Self {
        Color(1 << 24 | i as u32)
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color(2 << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }

    pub fn kind(self) -> ColorKind {
        match self.0 >> 24 {
            0 => ColorKind::Default,
            1 => ColorKind::Indexed(self.0 as u8),
            _ => ColorKind::Rgb((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8),
        }
    }
}

impl std::fmt::Debug for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.kind().fmt(f)
    }
}

pub mod flag {
    pub const BOLD: u16 = 1;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const REVERSE: u16 = 1 << 3;
    pub const HIDDEN: u16 = 1 << 4;
    pub const STRIKE: u16 = 1 << 5;
    pub const BLINK: u16 = 1 << 6;
    /// Left half of a double-width character.
    pub const WIDE: u16 = 1 << 7;
    /// Right half of a double-width character.
    pub const SPACER: u16 = 1 << 8;
    /// Left empty because a double-width character did not fit on the line.
    pub const WRAP_SPACER: u16 = 1 << 9;
    pub const UNDERLINE_SHIFT: u16 = 10;
    /// Underline style: 0 none, 1 single, 2 double, 3 curly, 4 dotted, 5 dashed.
    pub const UNDERLINE: u16 = 7 << UNDERLINE_SHIFT;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: u16,
}

impl Cell {
    pub const BLANK: Cell = Cell {
        ch: ' ',
        fg: Color::DEFAULT,
        bg: Color::DEFAULT,
        flags: 0,
    };

    pub fn has(&self, flags: u16) -> bool {
        self.flags & flags != 0
    }

    pub fn underline(&self) -> u16 {
        (self.flags & flag::UNDERLINE) >> flag::UNDERLINE_SHIFT
    }

    /// True if the cell looks the same as one never written to.
    pub fn is_blank(&self) -> bool {
        self.ch == ' ' && self.bg == Color::DEFAULT && self.flags & !flag::BOLD == 0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The line continues on the next row.
    pub wrapped: bool,
    /// Every cell from here on is `Cell::BLANK`. Lets scrolling skip the unused
    /// end of short lines, which is most of the work on wide windows.
    pub used: usize,
}

impl Row {
    pub fn new(cols: usize) -> Self {
        Row {
            cells: vec![Cell::BLANK; cols],
            wrapped: false,
            used: 0,
        }
    }

    pub fn resize(&mut self, cols: usize) {
        self.cells.resize(cols, Cell::BLANK);
        self.used = self.used.min(cols);
    }

    /// Fills part of the row.
    pub fn fill(&mut self, from: usize, to: usize, cell: Cell) {
        if cell != Cell::BLANK {
            self.used = self.used.max(to);
            self.cells[from..to].fill(cell);
        } else {
            let end = to.min(self.used);
            if from < end {
                self.cells[from..end].fill(cell);
            }
            if to >= self.used {
                self.used = self.used.min(from);
            }
        }
    }

    /// Length without trailing blank cells.
    pub fn occupied(&self) -> usize {
        self.cells[..self.used]
            .iter()
            .rposition(|c| !c.is_blank())
            .map_or(0, |i| i + 1)
    }
}
