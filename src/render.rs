//! Drawing a frame. Everything on screen is a rectangle: a plain colour, a
//! glyph from an atlas texture, or a curly underline. They go to the GPU as one
//! instanced draw call.

use std::collections::HashMap;

use glow::HasContext;

use crate::color::{Palette, Rgb};
use crate::font::{Fonts, Metrics, Style};
use crate::term::cell::{Cell, Color, ColorKind, flag};
use crate::term::{CursorShape, Frame};

const KIND_SOLID: u16 = 0;
const KIND_MASK: u16 = 1;
const KIND_COLOR: u16 = 2;
const KIND_CURLY: u16 = 3;

const VERTEX: &str = "
layout(location = 0) in ivec2 a_pos;
layout(location = 1) in uvec2 a_size;
layout(location = 2) in uvec2 a_uv;
layout(location = 3) in uint a_kind;
layout(location = 4) in vec4 a_color;
uniform vec2 u_screen;
out vec2 v_uv;
flat out vec2 v_size;
flat out uint v_kind;
flat out vec4 v_color;
void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    vec2 size = vec2(a_size);
    vec2 pos = (vec2(a_pos) + corner * size) / u_screen * 2.0 - 1.0;
    gl_Position = vec4(pos.x, -pos.y, 0.0, 1.0);
    v_uv = vec2(a_uv) + corner * size;
    v_size = size;
    v_kind = a_kind;
    v_color = a_color;
}";

const FRAGMENT: &str = "
uniform sampler2D u_mask;
uniform sampler2D u_image;
in vec2 v_uv;
flat in vec2 v_size;
flat in uint v_kind;
flat in vec4 v_color;
out vec4 color;
void main() {
    vec4 c = v_color;
    if (v_kind == 1u) {
        c.a *= texelFetch(u_mask, ivec2(v_uv), 0).r;
    } else if (v_kind == 2u) {
        c = texelFetch(u_image, ivec2(v_uv), 0);
    } else if (v_kind == 3u) {
        float stroke = max(v_size.y / 4.0, 1.0);
        float reach = (v_size.y - stroke) / 2.0;
        float y = v_size.y / 2.0 + reach * sin(v_uv.x / v_size.x * 6.2831853);
        c.a *= clamp(stroke / 2.0 + 0.5 - abs(v_uv.y - y), 0.0, 1.0);
    }
    color = vec4(c.rgb * c.a, c.a);
}";

#[repr(C)]
#[derive(Clone, Copy)]
struct Quad {
    pos: [i16; 2],
    size: [u16; 2],
    uv: [u16; 2],
    kind: u16,
    _pad: u16,
    color: [u8; 4],
}

const STRIDE: i32 = size_of::<Quad>() as i32;

/// A glyph's place in an atlas, or nothing for blanks.
#[derive(Clone, Copy)]
struct Sprite {
    left: i32,
    top: i32,
    size: [u16; 2],
    uv: [u16; 2],
    kind: u16,
}

/// A texture that glyphs are packed into, in rows.
struct Atlas {
    texture: glow::Texture,
    unit: u32,
    color: bool,
    /// Width and height; 0 until the first glyph arrives.
    size: u32,
    x: u32,
    y: u32,
    row_h: u32,
}

impl Atlas {
    fn new(gl: &glow::Context, unit: u32, color: bool) -> Result<Self, String> {
        // SAFETY: the context is current on this thread, here and below.
        let texture = unsafe { gl.create_texture()? };
        Ok(Atlas {
            texture,
            unit,
            color,
            size: 0,
            x: 0,
            y: 0,
            row_h: 0,
        })
    }

    fn formats(&self) -> (i32, u32) {
        if self.color {
            (glow::RGBA8 as i32, glow::RGBA)
        } else {
            (glow::R8 as i32, glow::RED)
        }
    }

    fn allocate(&mut self, gl: &glow::Context, size: u32) {
        let (internal, format) = self.formats();
        unsafe {
            gl.active_texture(glow::TEXTURE0 + self.unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal,
                size as i32,
                size as i32,
                0,
                format,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            for (name, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
            }
        }
        self.size = size;
        self.clear();
    }

    fn clear(&mut self) {
        (self.x, self.y, self.row_h) = (0, 0, 0);
    }

    /// Stores an image; `None` if there is no room left.
    fn insert(&mut self, gl: &glow::Context, w: u32, h: u32, data: &[u8]) -> Option<[u16; 2]> {
        if self.size == 0 {
            self.allocate(gl, 512);
        }
        if self.x + w > self.size {
            (self.x, self.y, self.row_h) = (0, self.y + self.row_h, 0);
        }
        if w > self.size || self.y + h > self.size {
            return None;
        }
        let (_, format) = self.formats();
        unsafe {
            gl.active_texture(glow::TEXTURE0 + self.unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                self.x as i32,
                self.y as i32,
                w as i32,
                h as i32,
                format,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(data)),
            );
        }
        let uv = [self.x as u16, self.y as u16];
        self.x += w;
        self.row_h = self.row_h.max(h);
        Some(uv)
    }
}

pub struct Renderer {
    gl: glow::Context,
    fonts: Fonts,
    screen: glow::UniformLocation,
    masks: Atlas,
    images: Atlas,
    max_atlas: u32,
    sprites: HashMap<(char, Style, bool), Option<Sprite>>,
    quads: Vec<Quad>,
    /// Space around the grid, in physical pixels.
    padding: i32,
    viewport: (u32, u32),
}

impl Renderer {
    pub fn new(gl: glow::Context, fonts: Fonts) -> Result<Self, String> {
        // SAFETY: the context is current on this thread. The attribute layout
        // matches `Quad`, and the program, array and buffer stay bound for good.
        unsafe {
            let program = link_program(&gl)?;
            gl.use_program(Some(program));
            let uniform = |name| {
                gl.get_uniform_location(program, name)
                    .ok_or(format!("missing uniform {name}"))
            };
            gl.uniform_1_i32(Some(&uniform("u_mask")?), 0);
            gl.uniform_1_i32(Some(&uniform("u_image")?), 1);
            let screen = uniform("u_screen")?;

            gl.bind_vertex_array(Some(gl.create_vertex_array()?));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(gl.create_buffer()?));
            gl.vertex_attrib_pointer_i32(0, 2, glow::SHORT, STRIDE, 0);
            gl.vertex_attrib_pointer_i32(1, 2, glow::UNSIGNED_SHORT, STRIDE, 4);
            gl.vertex_attrib_pointer_i32(2, 2, glow::UNSIGNED_SHORT, STRIDE, 8);
            gl.vertex_attrib_pointer_i32(3, 1, glow::UNSIGNED_SHORT, STRIDE, 12);
            gl.vertex_attrib_pointer_f32(4, 4, glow::UNSIGNED_BYTE, true, STRIDE, 16);
            for i in 0..5 {
                gl.enable_vertex_attrib_array(i);
                gl.vertex_attrib_divisor(i, 1);
            }
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            let max_atlas = gl
                .get_parameter_i32(glow::MAX_TEXTURE_SIZE)
                .clamp(1024, 4096) as u32;

            Ok(Renderer {
                masks: Atlas::new(&gl, 0, false)?,
                images: Atlas::new(&gl, 1, true)?,
                gl,
                fonts,
                screen,
                max_atlas,
                sprites: HashMap::new(),
                quads: Vec::new(),
                padding: 0,
                viewport: (0, 0),
            })
        }
    }

    pub fn gl(&self) -> &glow::Context {
        &self.gl
    }

    pub fn metrics(&self) -> Metrics {
        self.fonts.metrics()
    }

    pub fn set_font_size(&mut self, px: f32, padding: i32) {
        self.fonts.set_size(px);
        self.padding = padding;
        self.forget_glyphs();
    }

    pub fn set_viewport(&mut self, width: u32, height: u32) {
        self.viewport = (width, height);
        // SAFETY: the context is current.
        unsafe {
            self.gl.viewport(0, 0, width as i32, height as i32);
            self.gl
                .uniform_2_f32(Some(&self.screen), width as f32, height as f32);
        }
    }

    /// How many columns and rows fit in the window.
    pub fn grid_size(&self) -> (usize, usize) {
        let m = self.metrics();
        let fit =
            |total: u32, cell: i32| ((total as i32 - 2 * self.padding) / cell).max(1) as usize;
        (
            fit(self.viewport.0, m.cell_w),
            fit(self.viewport.1, m.cell_h),
        )
    }

    fn forget_glyphs(&mut self) {
        self.sprites.clear();
        self.masks.clear();
        self.images.clear();
    }

    pub fn draw(&mut self, frame: &Frame, focused: bool) {
        let Some(palette) = &frame.palette else {
            return;
        };
        // A full atlas is enlarged and the frame started over. Once at the
        // maximum size, glyphs that don't fit are left out rather than looping.
        while !self.build(frame, palette, focused) {}

        let bg = if frame.reverse_video {
            palette.fg
        } else {
            palette.bg
        };
        // SAFETY: the context is current, and `Quad` is plain old data without
        // uninitialised bytes, so it can be viewed as bytes.
        unsafe {
            let c = |v: u8| v as f32 / 255.0;
            self.gl.clear_color(c(bg.0), c(bg.1), c(bg.2), 1.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
            let bytes = std::slice::from_raw_parts(
                self.quads.as_ptr().cast::<u8>(),
                size_of_val(self.quads.as_slice()),
            );
            self.gl
                .buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            self.gl
                .draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, self.quads.len() as i32);
        }
    }

    /// Fills the list of rectangles. Returns false if the atlas was replaced
    /// halfway and it has to be done again.
    fn build(&mut self, frame: &Frame, palette: &Palette, focused: bool) -> bool {
        self.quads.clear();
        let m = self.metrics();
        let screen_bg = if frame.reverse_video {
            palette.fg
        } else {
            palette.bg
        };
        let block = frame
            .cursor
            .filter(|&(_, _, shape)| focused && shape == CursorShape::Block)
            .map(|(x, y, _)| (x, y));
        let origin = |x: usize, y: usize| {
            (
                self.padding + x as i32 * m.cell_w,
                self.padding + y as i32 * m.cell_h,
            )
        };

        // Backgrounds first, so no glyph is cut off by its neighbour's cell.
        for (y, row) in frame.cells.chunks_exact(frame.cols).enumerate() {
            let mut x = 0;
            while x < row.len() {
                let (_, bg) = colors(&row[x], palette, frame.reverse_video);
                let start = x;
                while x < row.len() && colors(&row[x], palette, frame.reverse_video).1 == bg {
                    x += 1;
                }
                if bg != screen_bg {
                    let (px, py) = origin(start, y);
                    let w = (x - start) as i32 * m.cell_w;
                    self.quads.push(solid(px, py, w, m.cell_h, bg));
                }
            }
        }
        if let Some((x, y)) = block {
            let (px, py) = origin(x, y);
            let wide = frame.cells[y * frame.cols + x].has(flag::WIDE);
            let w = m.cell_w * (1 + wide as i32);
            self.quads.push(solid(px, py, w, m.cell_h, palette.cursor));
        }

        for (i, cell) in frame.cells.iter().enumerate() {
            if cell.flags == 0 && cell.ch == ' ' {
                continue;
            }
            let (x, y) = (i % frame.cols, i / frame.cols);
            let (px, py) = (
                self.padding + x as i32 * m.cell_w,
                self.padding + y as i32 * m.cell_h,
            );
            let mut fg = colors(cell, palette, frame.reverse_video).0;
            if block == Some((x, y)) {
                fg = palette.bg;
            }
            if cell.has(flag::UNDERLINE) {
                underline(&mut self.quads, cell.underline(), px, py, &m, fg);
            }
            if cell.ch != ' ' && !cell.has(flag::HIDDEN) {
                let sprite = match self.sprite(cell) {
                    Ok(sprite) => sprite,
                    Err(AtlasReplaced) => return false,
                };
                if let Some(s) = sprite {
                    self.quads.push(Quad {
                        pos: [(px + s.left) as i16, (py + m.baseline - s.top) as i16],
                        size: s.size,
                        uv: s.uv,
                        kind: s.kind,
                        _pad: 0,
                        color: rgba(fg),
                    });
                }
            }
            if cell.has(flag::STRIKE) {
                self.quads
                    .push(solid(px, py + m.strikeout_y, m.cell_w, m.stroke, fg));
            }
        }

        if let Some((x, y, shape)) = frame.cursor
            && block.is_none()
        {
            let (px, py) = (
                self.padding + x as i32 * m.cell_w,
                self.padding + y as i32 * m.cell_h,
            );
            let (w, h, c) = (m.cell_w, m.cell_h, palette.cursor);
            let t = (m.cell_h / 12).max(1);
            match shape {
                CursorShape::Bar => self.quads.push(solid(px, py, t, h, c)),
                CursorShape::Underline => self.quads.push(solid(px, py + h - t, w, t, c)),
                // The outline of a block shows that the window isn't focused.
                CursorShape::Block => self.quads.extend([
                    solid(px, py, w, 1, c),
                    solid(px, py + h - 1, w, 1, c),
                    solid(px, py, 1, h, c),
                    solid(px + w - 1, py, 1, h, c),
                ]),
            }
        }
        true
    }

    /// Looks up a cell's glyph, drawing it into an atlas the first time.
    fn sprite(&mut self, cell: &Cell) -> Result<Option<Sprite>, AtlasReplaced> {
        let style = Style {
            bold: cell.has(flag::BOLD),
            italic: cell.has(flag::ITALIC),
        };
        let wide = cell.has(flag::WIDE);
        let key = (cell.ch, style, wide);
        if let Some(&sprite) = self.sprites.get(&key) {
            return Ok(sprite);
        }
        let mut sprite = None;
        if let Some(b) = self.fonts.draw(cell.ch, style, 1 + wide as i32) {
            let atlas = if b.color {
                &mut self.images
            } else {
                &mut self.masks
            };
            let uv = atlas.insert(&self.gl, b.width, b.height, &b.data);
            if uv.is_none() && atlas.size < self.max_atlas {
                let size = atlas.size * 2;
                atlas.allocate(&self.gl, size);
                self.forget_glyphs();
                return Err(AtlasReplaced);
            }
            sprite = uv.map(|uv| Sprite {
                left: b.left,
                top: b.top,
                size: [b.width as u16, b.height as u16],
                uv,
                kind: if b.color { KIND_COLOR } else { KIND_MASK },
            });
        }
        self.sprites.insert(key, sprite);
        Ok(sprite)
    }
}

struct AtlasReplaced;

fn rgba(Rgb(r, g, b): Rgb) -> [u8; 4] {
    [r, g, b, 255]
}

fn solid(x: i32, y: i32, w: i32, h: i32, color: Rgb) -> Quad {
    Quad {
        pos: [x as i16, y as i16],
        size: [w as u16, h as u16],
        uv: [0, 0],
        kind: KIND_SOLID,
        _pad: 0,
        color: rgba(color),
    }
}

fn underline(quads: &mut Vec<Quad>, style: u16, x: i32, y: i32, m: &Metrics, color: Rgb) {
    let (w, t) = (m.cell_w, m.stroke);
    let line = y + m.underline_y;
    match style {
        2 => {
            let second = (line + 2 * t).min(y + m.cell_h - t);
            quads.push(solid(x, second - 2 * t, w, t, color));
            quads.push(solid(x, second, w, t, color));
        }
        3 => {
            let h = (4 * t).min(m.cell_h);
            let top = (line - t).min(y + m.cell_h - h);
            quads.push(Quad {
                kind: KIND_CURLY,
                ..solid(x, top, w, h, color)
            });
        }
        4 => {
            for dx in (0..w).step_by(2 * t as usize) {
                quads.push(solid(x + dx, line, t.min(w - dx), t, color));
            }
        }
        5 => {
            quads.push(solid(x, line, w / 3, t, color));
            quads.push(solid(x + w - w / 3, line, w / 3, t, color));
        }
        _ => quads.push(solid(x, line, w, t, color)),
    }
}

/// Foreground and background after palette lookup, reverse and dim.
fn colors(cell: &Cell, palette: &Palette, reverse_video: bool) -> (Rgb, Rgb) {
    let resolve = |c: Color, default: Rgb| match c.kind() {
        ColorKind::Default => default,
        ColorKind::Indexed(i) => palette.indexed[i as usize],
        ColorKind::Rgb(r, g, b) => Rgb(r, g, b),
    };
    let (mut fg, mut bg) = (resolve(cell.fg, palette.fg), resolve(cell.bg, palette.bg));
    if cell.has(flag::REVERSE) != reverse_video {
        std::mem::swap(&mut fg, &mut bg);
    }
    if cell.has(flag::DIM) {
        fg = fg.mix(bg, 100);
    }
    (fg, bg)
}

/// SAFETY: the context must be current.
unsafe fn link_program(gl: &glow::Context) -> Result<glow::Program, String> {
    let header = if gl.version().is_embedded {
        "#version 300 es\nprecision highp float;\nprecision highp int;\n"
    } else {
        "#version 330 core\n"
    };
    unsafe {
        let program = gl.create_program()?;
        for (kind, source) in [
            (glow::VERTEX_SHADER, VERTEX),
            (glow::FRAGMENT_SHADER, FRAGMENT),
        ] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, &format!("{header}{source}"));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(format!("shader error: {}", gl.get_shader_info_log(shader)));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(format!(
                "shader link error: {}",
                gl.get_program_info_log(program)
            ));
        }
        Ok(program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn resolves_reverse_and_dim() {
        let p = Config::default().palette;
        let cell = Cell {
            fg: Color::indexed(1),
            ..Cell::BLANK
        };
        assert_eq!(colors(&cell, &p, false), (p.indexed[1], p.bg));
        let reversed = Cell {
            flags: flag::REVERSE,
            ..cell
        };
        assert_eq!(colors(&reversed, &p, false), (p.bg, p.indexed[1]));
        assert_eq!(colors(&reversed, &p, true), (p.indexed[1], p.bg));
        let dim = Cell {
            flags: flag::DIM,
            ..cell
        };
        assert_eq!(colors(&dim, &p, false).0, p.indexed[1].mix(p.bg, 100));
    }
}
