//! Colours and the 256-colour palette.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Parses the X11 colour forms programs send: `#rgb`, `#rrggbb`,
    /// `#rrrrggggbbbb` and `rgb:r/g/b` with one to four digits a channel.
    pub fn parse(s: &str) -> Option<Self> {
        let channel = |h: &str| -> Option<u8> {
            if h.is_empty() || h.len() > 4 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let max = (1u32 << (4 * h.len())) - 1;
            Some((u32::from_str_radix(h, 16).ok()? * 255 / max) as u8)
        };
        if let Some(h) = s.strip_prefix('#') {
            if !h.is_ascii() || h.is_empty() || h.len() % 3 != 0 {
                return None;
            }
            let n = h.len() / 3;
            return Some(Rgb(
                channel(&h[..n])?,
                channel(&h[n..2 * n])?,
                channel(&h[2 * n..])?,
            ));
        }
        let mut parts = s.strip_prefix("rgb:")?.split('/');
        let rgb = Rgb(
            channel(parts.next()?)?,
            channel(parts.next()?)?,
            channel(parts.next()?)?,
        );
        parts.next().is_none().then_some(rgb)
    }

    /// The form used in replies to colour queries.
    pub fn to_x11(self) -> String {
        let Rgb(r, g, b) = self;
        format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
    }

    /// Mixes `self` towards `other`; `t` is 0 to 255.
    pub fn mix(self, other: Rgb, t: u8) -> Rgb {
        let m = |a: u8, b: u8| ((a as u32 * (255 - t as u32) + b as u32 * t as u32) / 255) as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Palette {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    /// Text under a block cursor; the background colour if not set.
    pub cursor_text: Option<Rgb>,
    pub selection_bg: Rgb,
    /// Selected text; keeps its own colour if not set.
    pub selection_fg: Option<Rgb>,
    pub indexed: [Rgb; 256],
}

impl Palette {
    pub fn new(fg: Rgb, bg: Rgb, cursor: Rgb, ansi: [Rgb; 16]) -> Self {
        let mut indexed = [Rgb(0, 0, 0); 256];
        indexed[..16].copy_from_slice(&ansi);
        let level = |i: usize| if i == 0 { 0 } else { (55 + i * 40) as u8 };
        for (i, c) in indexed[16..232].iter_mut().enumerate() {
            *c = Rgb(level(i / 36), level(i / 6 % 6), level(i % 6));
        }
        for (i, c) in indexed[232..].iter_mut().enumerate() {
            let v = (8 + i * 10) as u8;
            *c = Rgb(v, v, v);
        }
        Palette {
            fg,
            bg,
            cursor,
            cursor_text: None,
            selection_bg: bg.mix(fg, 60),
            selection_fg: None,
            indexed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_x11_colours() {
        assert_eq!(Rgb::parse("#f80"), Some(Rgb(255, 136, 0)));
        assert_eq!(Rgb::parse("#102030"), Some(Rgb(16, 32, 48)));
        assert_eq!(Rgb::parse("rgb:ffff/8080/0000"), Some(Rgb(255, 128, 0)));
        for bad in [
            "",
            "#",
            "#12",
            "#gggggg",
            "rgb:1/2",
            "rgb:1/2/3/4",
            "#é1",
            "red",
        ] {
            assert_eq!(Rgb::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn builds_the_colour_cube() {
        let p = Palette::new(Rgb(0, 0, 0), Rgb(0, 0, 0), Rgb(0, 0, 0), [Rgb(1, 2, 3); 16]);
        assert_eq!(p.indexed[15], Rgb(1, 2, 3));
        assert_eq!(p.indexed[196], Rgb(255, 0, 0));
        assert_eq!(p.indexed[255], Rgb(238, 238, 238));
    }
}
