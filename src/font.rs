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
use swash::shape::ShapeContext;
use swash::text::{Codepoint, Script};
use swash::zeno::{Angle, Format, Transform};
use swash::{CacheKey, FontRef, NormalizedCoord};

use crate::config;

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
    /// Position on each axis of a variable font; empty for others.
    coords: Vec<NormalizedCoord>,
    file: Mapping,
    offset: u32,
    key: CacheKey,
}

impl Face {
    fn open(path: &str, index: i32, style: Style) -> io::Result<Self> {
        let bad = || io::Error::other(format!("cannot read font {path}"));
        let file = Mapping::open(Path::new(path))?;
        let font = FontRef::from_index(file.data(), (index & 0xffff) as usize).ok_or_else(bad)?;
        // The high bits select a named instance of a variable font. Otherwise
        // set the axes ourselves, if there are any.
        let instance = (index >> 16) & 0x7fff;
        let named = (instance as usize)
            .checked_sub(1)
            .and_then(|i| font.instances().nth(i));
        let weight = if style.bold { 700.0 } else { 400.0 };
        let axes = [("wght", weight), ("ital", style.italic as u8 as f32)];
        let coords = match named {
            Some(instance) => instance.normalized_coords().collect(),
            None => font.variations().normalized_coords(axes).collect(),
        };
        let (offset, key) = (font.offset, font.key);
        Ok(Face {
            path: path.into(),
            index,
            coords,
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

/// A glyph ready to be drawn.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GlyphId {
    face: u16,
    glyph: u16,
    /// Imitated styles, for families that lack them.
    bold: bool,
    italic: bool,
    /// Cells it may take up; 0 if it may stick out, as in ligatures.
    cells: u8,
    /// Size in percent, reduced to make symbols of several glyphs fit.
    scale: u8,
}

/// Where shaping put a glyph.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub id: GlyphId,
    /// Which cell of the run it belongs to.
    pub cell: usize,
    /// Offset from that cell, in pixels.
    pub x: f32,
    pub y: f32,
}

pub struct Fonts {
    fc: Fontconfig,
    config: config::Font,
    /// Size in pixels per em.
    px: f32,
    faces: Vec<Face>,
    /// The main family's face for each style, found when first needed.
    styles: [Option<usize>; 4],
    /// Fallback faces for characters the main family lacks.
    fallback: HashMap<(char, Style, bool), Option<usize>>,
    features: Vec<(String, u16)>,
    context: ScaleContext,
    shaper: ShapeContext,
    metrics: Metrics,
}

impl Fonts {
    pub fn new(config: &config::Font, px: f32) -> io::Result<Self> {
        let fc = Fontconfig::new().ok_or_else(|| io::Error::other("fontconfig failed to start"))?;
        let mut features = Vec::new();
        if !config.ligatures {
            features.extend(["liga", "clig", "calt"].map(|tag| (tag.to_string(), 0)));
        }
        features.extend(config.features.iter().map(|f| match f.strip_prefix('-') {
            Some(tag) => (tag.to_string(), 0),
            None => (f.clone(), 1),
        }));
        let mut fonts = Fonts {
            fc,
            config: config.clone(),
            px,
            faces: Vec::new(),
            styles: [None; 4],
            fallback: HashMap::new(),
            features,
            context: ScaleContext::new(),
            shaper: ShapeContext::new(),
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
            .search(Style::default(), None, false)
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
        let face = &self.faces[self.styles[0].unwrap_or(0)];
        let (font, coords) = (face.font(), &face.coords);
        let m = font.metrics(coords).scale(self.px);
        let glyphs = font.glyph_metrics(coords).scale(self.px);
        let advance = glyphs.advance_width(font.charmap().map('0'));
        let leading = m.leading.max(0.0);
        let natural = m.ascent + m.descent + leading;
        let height = natural * self.config.line_height;
        let baseline = (m.ascent + (height - natural + leading) / 2.0).round() as i32;
        let stroke = (m.stroke_size.round() as i32).max(1);
        let cell_h = (height.ceil() as i32).max(1);
        let lowest = (cell_h - stroke).max(baseline + 1);
        self.metrics = Metrics {
            cell_w: (advance.round() as i32).max(1),
            cell_h,
            baseline,
            underline_y: (baseline - m.underline_offset.round() as i32).clamp(baseline + 1, lowest),
            strikeout_y: baseline - m.strikeout_offset.round() as i32,
            stroke,
        };
    }

    /// Asks fontconfig for a face, optionally one that has a given character.
    fn search(&mut self, style: Style, c: Option<char>, emoji: bool) -> Option<usize> {
        let mut pattern = Pattern::new(&self.fc).ok()?;
        if emoji {
            pattern.add_string(c"family", c"emoji").ok()?;
        }
        let family = CString::new(self.config.family.as_str()).ok()?;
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
        let same = |f: &Face| f.path == Path::new(path) && f.index == index;
        if let Some(i) = self
            .faces
            .iter()
            .position(|f| same(f) && f.coords.is_empty())
        {
            return Some(i);
        }
        let face = Face::open(path, index, style).ok()?;
        if let Some(i) = self
            .faces
            .iter()
            .position(|f| same(f) && f.coords == face.coords)
        {
            return Some(i);
        }
        self.faces.push(face);
        Some(self.faces.len() - 1)
    }

    fn style_face(&mut self, style: Style) -> usize {
        if let Some(i) = self.styles[style.index()] {
            return i;
        }
        let i = self
            .search(style, None, false)
            .or(self.styles[0])
            .unwrap_or(0);
        self.styles[style.index()] = Some(i);
        i
    }

    /// Picks the face for a character. `emoji` prefers a colour picture.
    fn find(&mut self, c: char, style: Style, emoji: bool) -> usize {
        let main = self.style_face(style);
        if !emoji && self.faces[main].glyph(c) != 0 {
            return main;
        }
        if let Some(&face) = self.fallback.get(&(c, style, emoji)) {
            return face.unwrap_or(main);
        }
        let found = self.search(style, Some(c), emoji);
        let face = found.filter(|&i| self.faces[i].glyph(c) != 0);
        self.fallback.insert((c, style, emoji), face);
        face.unwrap_or(main)
    }

    /// Turns text into glyphs. `text` is either a run of ASCII, one character a
    /// cell, or a single symbol that takes up `cells` cells.
    pub fn shape(&mut self, text: &str, style: Style, cells: u8) -> Vec<Placed> {
        let Some(first) = text.chars().next() else {
            return Vec::new();
        };
        let ascii = text.is_ascii();
        let emoji = !text.contains('\u{fe0e}')
            && (is_emoji(first) || text.contains(['\u{fe0f}', '\u{20e3}', '\u{200d}']));
        let face = self.find(first, style, emoji);
        // Imitate bold and italic if the family has no such face.
        let regular = self.styles[0] == Some(face);
        let id = GlyphId {
            face: face as u16,
            glyph: 0,
            bold: style.bold && regular,
            italic: style.italic && regular,
            cells: if self.styles.contains(&Some(face)) {
                0
            } else {
                cells
            },
            scale: 100,
        };

        let script = match first.script() {
            Script::Common | Script::Inherited | Script::Unknown => Script::Latin,
            script => script,
        };
        let features = self
            .features
            .iter()
            .map(|(tag, value)| (tag.as_str(), *value));
        let mut shaper = self
            .shaper
            .builder(self.faces[face].font())
            .script(script)
            .size(self.px)
            .normalized_coords(&self.faces[face].coords)
            .features(features)
            .build();
        // Which font to use is settled, and the selectors that ask for a picture
        // or for text would only keep glyphs from combining.
        let selector = ['\u{fe0e}', '\u{fe0f}'];
        if text.contains(selector) {
            shaper.add_str(&text.replace(selector, ""));
        } else {
            shaper.add_str(text);
        }
        let mut out: Vec<Placed> = Vec::new();
        let mut pen = 0.0;
        shaper.shape_with(|cluster| {
            // Every ASCII character sits in its own cell, whatever its advance.
            let mut cell = 0;
            if ascii {
                cell = cluster.source.start as usize;
                pen = 0.0;
            }
            for g in cluster.glyphs {
                let id = GlyphId { glyph: g.id, ..id };
                out.push(Placed {
                    id,
                    cell,
                    x: pen + g.x,
                    y: g.y,
                });
                pen += g.advance;
            }
        });
        if emoji || out.iter().all(|g| g.id.glyph == 0) && !ascii {
            // Parts the font can't combine would pile up, as would the boxes for
            // characters no font has; show one.
            out.truncate(1);
        } else if out.len() > 1 && id.cells > 0 {
            let limit = (self.metrics.cell_w * id.cells as i32) as f32;
            let scale = (limit / pen * 100.0).clamp(20.0, 100.0) as u8;
            for glyph in &mut out {
                glyph.id.cells = 0;
                glyph.id.scale = scale;
                glyph.x *= scale as f32 / 100.0;
                glyph.y *= scale as f32 / 100.0;
            }
        }
        out
    }

    /// Draws a glyph.
    pub fn draw(&mut self, id: GlyphId) -> Option<Bitmap> {
        let limit = self.metrics.cell_w * id.cells.max(1) as i32;
        let mut image = self.render(id, self.px * id.scale as f32 / 100.0)?;
        let color = image.content == Content::Color;
        let width = image.placement.width as i32;
        // Symbols from other fonts are often too large for the cell.
        if width > limit && (color || id.cells > 0) {
            image = self.render(id, self.px * limit as f32 / width as f32)?;
        }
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

    fn render(&mut self, id: GlyphId, px: f32) -> Option<Image> {
        let face = &self.faces[id.face as usize];
        let mut scaler = self
            .context
            .builder(face.font())
            .size(px)
            .normalized_coords(&face.coords)
            .hint(true)
            .build();
        let mut render = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ]);
        render.format(Format::Alpha);
        if id.bold {
            render.embolden(px / 40.0);
        }
        if id.italic {
            render.transform(Some(Transform::skew(
                Angle::from_degrees(14.0),
                Angle::ZERO,
            )));
        }
        render
            .render(&mut scaler, id.glyph)
            .filter(|i| i.placement.width > 0 && i.placement.height > 0)
    }
}

/// Characters normally shown as colour pictures.
fn is_emoji(c: char) -> bool {
    matches!(c, '\u{1f300}'..='\u{1faff}' | '\u{1f000}'..='\u{1f0ff}' | '\u{1f1e6}'..='\u{1f1ff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Nix sandbox has no fonts installed, which leaves nothing to test.
    fn fonts(config: config::Font) -> Option<Fonts> {
        Fonts::new(&config, 16.0).ok()
    }

    #[test]
    fn ascii_glyphs_stay_in_their_cells() {
        let Some(mut fonts) = fonts(config::Font::default()) else {
            return;
        };
        let glyphs = fonts.shape("abc", Style::default(), 1);
        assert_eq!(glyphs.iter().map(|g| g.cell).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(glyphs.iter().all(|g| g.x.abs() < 1.0));
        assert!(fonts.draw(glyphs[0].id).is_some());
        assert!(fonts.shape("", Style::default(), 1).is_empty());
    }

    #[test]
    fn line_height_scales_the_cell() {
        let Some(normal) = fonts(config::Font::default()) else {
            return;
        };
        let tall = config::Font {
            line_height: 2.0,
            ..config::Font::default()
        };
        let tall = fonts(tall).unwrap().metrics();
        let normal = normal.metrics();
        assert!((tall.cell_h - 2 * normal.cell_h).abs() <= 1);
        assert_eq!(tall.cell_w, normal.cell_w);
        assert!(tall.baseline > normal.baseline && tall.underline_y < tall.cell_h);
    }

    #[test]
    fn combined_emoji_become_one_glyph() {
        let Some(mut fonts) = fonts(config::Font::default()) else {
            return;
        };
        let face = fonts.find('🙂', Style::default(), true);
        if fonts.faces[face].glyph('🙂') == 0 {
            return; // no emoji font
        }
        let keycap = fonts.shape("1\u{fe0f}\u{20e3}", Style::default(), 2);
        let digit = fonts.shape("1", Style::default(), 1);
        assert_eq!(keycap.len(), 1);
        assert_ne!(keycap[0].id, digit[0].id);
        assert_eq!(
            fonts
                .shape("👨\u{200d}👩\u{200d}👧", Style::default(), 2)
                .len(),
            1
        );
    }

    #[test]
    fn symbols_of_several_glyphs_fit_their_cells() {
        let Some(mut fonts) = fonts(config::Font::default()) else {
            return;
        };
        let limit = fonts.metrics().cell_w as f32;
        for glyph in fonts.shape("स्ते", Style::default(), 1) {
            assert!(glyph.x < limit, "{glyph:?}");
        }
    }
}
