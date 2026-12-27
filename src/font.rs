//! Finding fonts with fontconfig and drawing glyphs with swash.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use fontconfig::{CharSet, Fontconfig, Pattern};
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use swash::scale::image::{Content, Image};
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform};
use swash::{CacheKey, FontRef};

const FC_WEIGHT_REGULAR: i32 = 80;
const FC_WEIGHT_BOLD: i32 = 200;
const FC_SLANT_ROMAN: i32 = 0;
const FC_SLANT_ITALIC: i32 = 100;
const FC_MONO: i32 = 100;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
}

impl Style {
    fn index(self) -> usize {
        self.bold as usize | (self.italic as usize) << 1
    }
}

/// Sizes in whole physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub cell_w: i32,
    pub cell_h: i32,
    /// Distance from the top of the cell to the baseline.
    pub baseline: i32,
    pub underline_y: i32,
    pub strikeout_y: i32,
    /// Thickness of lines.
    pub stroke: i32,
}

/// A drawn glyph. `left` and `top` place it relative to the baseline origin.
pub struct Bitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Colour glyphs have four bytes a pixel, others one.
    pub color: bool,
    pub data: Vec<u8>,
}

/// A read-only file mapping, so large fonts are only paged in where used.
struct Mapping {
    ptr: *mut std::ffi::c_void,
    len: usize,
}

// SAFETY: the mapping is private, read-only and owned by this value.
unsafe impl Send for Mapping {}

impl Mapping {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        // SAFETY: a fresh private mapping of a regular file.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                ProtFlags::READ,
                MapFlags::PRIVATE,
                &file,
                0,
            )?
        };
        Ok(Mapping { ptr, len })
    }

    fn data(&self) -> &[u8] {
        // SAFETY: valid for `len` bytes until dropped.
        unsafe { std::slice::from_raw_parts(self.ptr.cast(), self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: mapped in `open`, and no slice outlives `self`.
        let _ = unsafe { munmap(self.ptr, self.len) };
    }
}

struct Face {
    path: PathBuf,
    index: i32,
    file: Mapping,
    offset: u32,
    key: CacheKey,
}

impl Face {
    fn open(path: &str, index: i32) -> io::Result<Self> {
        let bad = || io::Error::other(format!("cannot read font {path}"));
        let file = Mapping::open(Path::new(path))?;
        // The high bits select a named instance of a variable font.
        let font = FontRef::from_index(file.data(), (index & 0xffff) as usize).ok_or_else(bad)?;
        let (offset, key) = (font.offset, font.key);
        Ok(Face {
            path: path.into(),
            index,
            file,
            offset,
            key,
        })
    }

    fn font(&self) -> FontRef<'_> {
        FontRef {
            data: self.file.data(),
            offset: self.offset,
            key: self.key,
        }
    }

    fn glyph(&self, c: char) -> u16 {
        self.font().charmap().map(c)
    }
}

pub struct Fonts {
    fc: Fontconfig,
    family: String,
    /// Size in pixels per em.
    px: f32,
    faces: Vec<Face>,
    /// The main family's face for each style, found when first needed.
    styles: [Option<usize>; 4],
    /// Fallback faces for characters the main family lacks.
    fallback: HashMap<(char, Style), Option<usize>>,
    context: ScaleContext,
    metrics: Metrics,
}

impl Fonts {
    pub fn new(family: &str, px: f32) -> io::Result<Self> {
        let fc = Fontconfig::new().ok_or_else(|| io::Error::other("fontconfig failed to start"))?;
        let mut fonts = Fonts {
            fc,
            family: family.into(),
            px,
            faces: Vec::new(),
            styles: [None; 4],
            fallback: HashMap::new(),
            context: ScaleContext::new(),
            metrics: Metrics {
                cell_w: 1,
                cell_h: 1,
                baseline: 1,
                underline_y: 0,
                strikeout_y: 0,
                stroke: 1,
            },
        };
        let regular = fonts
            .search(Style::default(), None)
            .ok_or_else(|| io::Error::other("no usable font found; is any font installed?"))?;
        fonts.styles[0] = Some(regular);
        fonts.set_size(px);
        Ok(fonts)
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    pub fn set_size(&mut self, px: f32) {
        self.px = px.clamp(4.0, 400.0);
        let font = self.faces[self.styles[0].unwrap_or(0)].font();
        let m = font.metrics(&[]).scale(self.px);
        let advance = font
            .glyph_metrics(&[])
            .scale(self.px)
            .advance_width(font.charmap().map('0'));
        let leading = m.leading.max(0.0);
        let baseline = (m.ascent + leading / 2.0).round() as i32;
        let stroke = (m.stroke_size.round() as i32).max(1);
        let cell_h = ((m.ascent + m.descent + leading).ceil() as i32).max(1);
        self.metrics = Metrics {
            cell_w: (advance.round() as i32).max(1),
            cell_h,
            baseline,
            underline_y: (baseline - m.underline_offset.round() as i32)
                .clamp(baseline + 1, (cell_h - stroke).max(baseline + 1)),
            strikeout_y: baseline - m.strikeout_offset.round() as i32,
            stroke,
        };
    }

    /// Asks fontconfig for a face, optionally one that has a given character.
    fn search(&mut self, style: Style, c: Option<char>) -> Option<usize> {
        let mut pattern = Pattern::new(&self.fc).ok()?;
        if c.is_some_and(is_emoji) {
            pattern.add_string(c"family", c"emoji").ok()?;
        }
        let family = CString::new(self.family.as_str()).ok()?;
        pattern.add_string(c"family", &family).ok()?;
        let weight = if style.bold {
            FC_WEIGHT_BOLD
        } else {
            FC_WEIGHT_REGULAR
        };
        let slant = if style.italic {
            FC_SLANT_ITALIC
        } else {
            FC_SLANT_ROMAN
        };
        pattern.add_integer(c"weight", weight).ok()?;
        pattern.add_integer(c"slant", slant).ok()?;
        pattern.add_integer(c"spacing", FC_MONO).ok()?;
        if let Some(c) = c {
            let mut set = CharSet::new(&self.fc).ok()?;
            set.add_char(c).ok()?;
            pattern.add_charset(set).ok()?;
        }
        pattern.config_substitute().ok()?;
        pattern.default_substitute();
        let found = pattern.font_match().ok()?;
        let (path, index) = (found.filename().ok()?, found.face_index().unwrap_or(0));
        if let Some(i) = self
            .faces
            .iter()
            .position(|f| f.path == Path::new(path) && f.index == index)
        {
            return Some(i);
        }
        let face = Face::open(path, index).ok()?;
        self.faces.push(face);
        Some(self.faces.len() - 1)
    }

    fn style_face(&mut self, style: Style) -> usize {
        if let Some(i) = self.styles[style.index()] {
            return i;
        }
        let i = self.search(style, None).or(self.styles[0]).unwrap_or(0);
        self.styles[style.index()] = Some(i);
        i
    }

    /// Picks the face and glyph for a character; glyph 0 is the "missing" box.
    fn find(&mut self, c: char, style: Style) -> (usize, u16) {
        let main = self.style_face(style);
        let glyph = self.faces[main].glyph(c);
        if glyph != 0 && !is_emoji(c) {
            return (main, glyph);
        }
        let face = match self.fallback.get(&(c, style)) {
            Some(&face) => face,
            None => {
                let face = self
                    .search(style, Some(c))
                    .filter(|&i| self.faces[i].glyph(c) != 0);
                self.fallback.insert((c, style), face);
                face
            }
        };
        face.map_or((main, glyph), |i| (i, self.faces[i].glyph(c)))
    }

    /// Draws a character that may take up `cells` cells.
    pub fn draw(&mut self, c: char, style: Style, cells: i32) -> Option<Bitmap> {
        let (face, glyph) = self.find(c, style);
        // Imitate bold and italic if the family has no such face.
        let regular = self.styles[0] == Some(face);
        let (bold, italic) = (style.bold && regular, style.italic && regular);
        let limit = self.metrics.cell_w * cells;

        let image = self.render(face, glyph, self.px, bold, italic)?;
        let too_wide = image.content == Content::Color && image.placement.width as i32 > limit;
        let mut image = if too_wide {
            let px = self.px * limit as f32 / image.placement.width as f32;
            self.render(face, glyph, px, bold, italic)?
        } else {
            image
        };
        let color = image.content == Content::Color;
        if color {
            // Centre emoji in the cell; their baselines don't match the text.
            let p = &mut image.placement;
            p.left = (limit - p.width as i32) / 2;
            p.top = self.metrics.baseline - (self.metrics.cell_h - p.height as i32) / 2;
        }
        Some(Bitmap {
            left: image.placement.left,
            top: image.placement.top,
            width: image.placement.width,
            height: image.placement.height,
            color,
            data: image.data,
        })
    }

    fn render(
        &mut self,
        face: usize,
        glyph: u16,
        px: f32,
        bold: bool,
        italic: bool,
    ) -> Option<Image> {
        let font = self.faces[face].font();
        let mut scaler = self.context.builder(font).size(px).hint(true).build();
        let mut render = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ]);
        render.format(Format::Alpha);
        if bold {
            render.embolden(px / 40.0);
        }
        if italic {
            render.transform(Some(Transform::skew(
                Angle::from_degrees(14.0),
                Angle::ZERO,
            )));
        }
        render
            .render(&mut scaler, glyph)
            .filter(|i| i.placement.width > 0 && i.placement.height > 0)
    }
}

/// Characters normally shown as colour pictures.
fn is_emoji(c: char) -> bool {
    matches!(c, '\u{1f300}'..='\u{1faff}' | '\u{1f000}'..='\u{1f0ff}' | '\u{1f1e6}'..='\u{1f1ff}')
}
