//! Drawing a frame.
//!
//! Text, backgrounds and lines are rectangles: a plain colour, a glyph from an
//! atlas texture, or a curly underline. They go to the GPU in instanced draw
//! calls and stay there until the text changes, so video costs no text work.
//! Images are drawn one by one, below or above the text.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use glow::HasContext;

use crate::boxdraw;
use crate::color::{Palette, Rgb};
use crate::config::Fit;
use crate::font::{Fonts, GlyphId, Metrics, Placed, Style};
use crate::term::cell::{Cell, Color, ColorKind, Extra, flag};
use crate::term::graphics::{Picture, Pixels};
use crate::term::{CursorShape, Frame};

const KIND_SOLID: u16 = 0;
const KIND_MASK: u16 = 1;
const KIND_COLOR: u16 = 2;
const KIND_CURLY: u16 = 3;

/// Images below this level go under cell backgrounds too, says the protocol.
const BELOW_BACKGROUND: i32 = i32::MIN / 2;

/// Shaped words kept before starting over.
const MAX_WORDS: usize = 8192;

const TEXT_VERTEX: &str = "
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

const TEXT_FRAGMENT: &str = "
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

const IMAGE_VERTEX: &str = "
uniform vec2 u_screen;
uniform vec4 u_dest;
uniform vec4 u_source;
out vec2 v_at;
void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    vec2 pos = (u_dest.xy + corner * u_dest.zw) / u_screen * 2.0 - 1.0;
    gl_Position = vec4(pos.x, -pos.y, 0.0, 1.0);
    v_at = u_source.xy + corner * u_source.zw;
}";

// RGB frames are uploaded as they are, one byte a texel in a texture three
// times as wide, and put together here. Drivers convert real RGB textures on
// the CPU, which for video costs more than everything else combined.
const IMAGE_FRAGMENT: &str = "
uniform sampler2D u_texture;
uniform vec2 u_size;
uniform bool u_packed;
uniform vec2 u_scale;
uniform float u_opacity;
in vec2 v_at;
out vec4 color;
vec3 pixel(ivec2 p) {
    p = clamp(p, ivec2(0), ivec2(u_size) - 1);
    return vec3(
        texelFetch(u_texture, ivec2(p.x * 3, p.y), 0).r,
        texelFetch(u_texture, ivec2(p.x * 3 + 1, p.y), 0).r,
        texelFetch(u_texture, ivec2(p.x * 3 + 2, p.y), 0).r);
}
vec3 smooth_pixel(vec2 at) {
    vec2 p = at - 0.5;
    ivec2 i = ivec2(floor(p));
    vec2 f = p - floor(p);
    return mix(
        mix(pixel(i), pixel(i + ivec2(1, 0)), f.x),
        mix(pixel(i + ivec2(0, 1)), pixel(i + ivec2(1, 1)), f.x), f.y);
}
void main() {
    vec4 c;
    if (!u_packed) {
        c = texture(u_texture, v_at / u_size);
    } else if (u_scale == vec2(1.0)) {
        c = vec4(pixel(ivec2(floor(v_at))), 1.0);
    } else {
        // Average several points when shrinking, so no detail flickers.
        ivec2 n = clamp(ivec2(ceil(u_scale)), ivec2(1), ivec2(4));
        vec3 sum = vec3(0.0);
        for (int y = 0; y < n.y; y++) {
            for (int x = 0; x < n.x; x++) {
                vec2 offset = (vec2(x, y) + 0.5) / vec2(n) - 0.5;
                sum += smooth_pixel(v_at + offset * u_scale);
            }
        }
        c = vec4(sum / float(n.x * n.y), 1.0);
    }
    color = c * u_opacity;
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SpriteKey {
    Glyph(GlyphId),
    /// Characters drawn by `boxdraw`.
    Shape(char),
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
            set_filter(gl, glow::NEAREST, glow::NEAREST, glow::CLAMP_TO_EDGE);
            tex_image(gl, internal, size, size, format, None);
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
            tex_sub_image(gl, self.x, self.y, w, h, format, data);
        }
        let uv = [self.x as u16, self.y as u16];
        self.x += w;
        self.row_h = self.row_h.max(h);
        Some(uv)
    }
}

/// An image on the GPU.
struct Texture {
    texture: glow::Texture,
    width: u32,
    height: u32,
    /// RGB stored as single bytes.
    packed: bool,
}

/// How to draw, apart from the contents of the terminal.
#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    pub focused: bool,
    /// Off during the dark half of a blink.
    pub cursor_on: bool,
    pub cursor_shape: CursorShape,
    pub opacity: f32,
    pub image_opacity: f32,
    pub image_fit: Fit,
}

/// What the text on the GPU was made from.
#[derive(Default)]
struct Drawn {
    cells: Vec<Cell>,
    extras: Vec<(usize, Extra)>,
    cols: usize,
    cursor: Option<(usize, usize)>,
    palette: Option<Palette>,
    reverse_video: bool,
    look: Option<Look>,
}

impl Drawn {
    fn matches(&self, frame: &Frame, look: &Look) -> bool {
        self.look == Some(*look)
            && self.cols == frame.cols
            && self.cursor == frame.cursor
            && self.reverse_video == frame.reverse_video
            && self.cells == frame.cells
            && self.extras == frame.extras
            && self.palette == frame.palette
    }

    fn update(&mut self, frame: &Frame, look: &Look) {
        self.look = Some(*look);
        self.cols = frame.cols;
        self.cursor = frame.cursor;
        self.reverse_video = frame.reverse_video;
        self.cells.clone_from(&frame.cells);
        self.extras.clone_from(&frame.extras);
        self.palette.clone_from(&frame.palette);
    }
}

struct ImageProgram {
    program: glow::Program,
    vertices: glow::VertexArray,
    screen: glow::UniformLocation,
    dest: glow::UniformLocation,
    source: glow::UniformLocation,
    size: glow::UniformLocation,
    packed: glow::UniformLocation,
    scale: glow::UniformLocation,
    opacity: glow::UniformLocation,
}

pub struct Renderer {
    gl: glow::Context,
    fonts: Fonts,
    program: glow::Program,
    vertices: glow::VertexArray,
    screen: glow::UniformLocation,
    masks: Atlas,
    images: Atlas,
    max_texture: u32,
    sprites: HashMap<SpriteKey, Option<Sprite>>,
    words: HashMap<(String, Style, u8), Rc<[Placed]>>,
    quads: Vec<Quad>,
    /// How many of the quads are backgrounds.
    backgrounds: usize,
    drawn: Drawn,
    image_program: ImageProgram,
    textures: HashMap<u64, Texture>,
    /// Textures to reuse for the next video frames.
    spare: Vec<Texture>,
    background: Option<Texture>,
    /// Space left of and above the grid, in physical pixels.
    padding: (i32, i32),
    viewport: (u32, u32),
}

impl Renderer {
    pub fn new(gl: glow::Context, fonts: Fonts) -> Result<Self, String> {
        // SAFETY: the context is current on this thread. The attributes match
        // the layout of `Quad`.
        unsafe {
            let program = link_program(&gl, TEXT_VERTEX, TEXT_FRAGMENT)?;
            gl.use_program(Some(program));
            let uniform = |program, name| {
                gl.get_uniform_location(program, name)
                    .ok_or(format!("missing uniform {name}"))
            };
            gl.uniform_1_i32(Some(&uniform(program, "u_mask")?), 0);
            gl.uniform_1_i32(Some(&uniform(program, "u_image")?), 1);
            let screen = uniform(program, "u_screen")?;

            let vertices = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vertices));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(gl.create_buffer()?));
            for i in 0..5 {
                gl.enable_vertex_attrib_array(i);
                gl.vertex_attrib_divisor(i, 1);
            }

            let p = link_program(&gl, IMAGE_VERTEX, IMAGE_FRAGMENT)?;
            gl.use_program(Some(p));
            gl.uniform_1_i32(Some(&uniform(p, "u_texture")?), 2);
            let image_program = ImageProgram {
                program: p,
                vertices: gl.create_vertex_array()?,
                screen: uniform(p, "u_screen")?,
                dest: uniform(p, "u_dest")?,
                source: uniform(p, "u_source")?,
                size: uniform(p, "u_size")?,
                packed: uniform(p, "u_packed")?,
                scale: uniform(p, "u_scale")?,
                opacity: uniform(p, "u_opacity")?,
            };

            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            let max_texture = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE).max(1024) as u32;

            Ok(Renderer {
                masks: Atlas::new(&gl, 0, false)?,
                images: Atlas::new(&gl, 1, true)?,
                gl,
                fonts,
                program,
                vertices,
                screen,
                max_texture,
                sprites: HashMap::new(),
                words: HashMap::new(),
                quads: Vec::new(),
                backgrounds: 0,
                drawn: Drawn::default(),
                image_program,
                textures: HashMap::new(),
                spare: Vec::new(),
                background: None,
                padding: (0, 0),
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

    pub fn padding(&self) -> (i32, i32) {
        self.padding
    }

    pub fn set_padding(&mut self, x: i32, y: i32) {
        self.padding = (x, y);
        self.drawn = Drawn::default();
    }

    pub fn set_font_size(&mut self, px: f32) {
        self.fonts.set_size(px);
        self.forget_glyphs();
    }

    pub fn set_fonts(&mut self, fonts: Fonts) {
        self.fonts = fonts;
        self.forget_glyphs();
    }

    fn forget_glyphs(&mut self) {
        self.sprites.clear();
        self.words.clear();
        self.masks.clear();
        self.images.clear();
        self.drawn = Drawn::default();
    }

    pub fn set_viewport(&mut self, width: u32, height: u32) {
        self.viewport = (width, height);
        let (w, h) = (width as f32, height as f32);
        // SAFETY: the context is current.
        unsafe {
            self.gl.viewport(0, 0, width as i32, height as i32);
            self.gl.use_program(Some(self.program));
            self.gl.uniform_2_f32(Some(&self.screen), w, h);
            self.gl.use_program(Some(self.image_program.program));
            self.gl
                .uniform_2_f32(Some(&self.image_program.screen), w, h);
        }
    }

    /// How many columns and rows fit in the window.
    pub fn grid_size(&self) -> (usize, usize) {
        let m = self.metrics();
        let fit = |total: u32, padding: i32, cell: i32| {
            ((total as i32 - 2 * padding) / cell).max(1) as usize
        };
        (
            fit(self.viewport.0, self.padding.0, m.cell_w),
            fit(self.viewport.1, self.padding.1, m.cell_h),
        )
    }

    pub fn max_texture(&self) -> u32 {
        self.max_texture
    }

    /// Sets or removes the background image, given as RGBA pixels.
    pub fn set_background(&mut self, image: Option<(u32, u32, Vec<u8>)>) {
        // SAFETY: the context is current.
        unsafe {
            if let Some(old) = self.background.take() {
                self.gl.delete_texture(old.texture);
            }
            let Some((width, height, mut data)) = image else {
                return;
            };
            let Ok(texture) = self.gl.create_texture() else {
                return;
            };
            premultiply(&mut data);
            self.gl.active_texture(glow::TEXTURE2);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            set_filter(
                &self.gl,
                glow::LINEAR_MIPMAP_LINEAR,
                glow::LINEAR,
                glow::REPEAT,
            );
            tex_image(
                &self.gl,
                glow::RGBA8 as i32,
                width,
                height,
                glow::RGBA,
                Some(&data),
            );
            self.gl.generate_mipmap(glow::TEXTURE_2D);
            self.background = Some(Texture {
                texture,
                width,
                height,
                packed: false,
            });
        }
    }

    /// Draws a frame. Returns the images that are now on the GPU, with their
    /// pixels, which the terminal doesn't need to keep any longer.
    pub fn draw(&mut self, frame: &mut Frame, look: &Look) -> Vec<(u64, Arc<Vec<u8>>)> {
        let uploaded = self.upload(frame);
        let frame = &*frame;
        let Some(palette) = &frame.palette else {
            return uploaded;
        };
        let new_text = !self.drawn.matches(frame, look);
        if new_text {
            // A full atlas is enlarged and the text started over. Once at the
            // maximum size, glyphs that don't fit are left out instead.
            while !self.build(frame, palette, look) {}
            self.drawn.update(frame, look);
        }

        let bg = if frame.reverse_video {
            palette.fg
        } else {
            palette.bg
        };
        let c = |v: u8| v as f32 / 255.0 * look.opacity;
        let split = |low: i32, high: i32| {
            frame
                .pictures
                .iter()
                .filter(move |p| p.z >= low && p.z < high)
        };
        // SAFETY: the context is current, and `Quad` is plain old data without
        // uninitialised bytes, so it can be viewed as bytes.
        unsafe {
            self.gl.clear_color(c(bg.0), c(bg.1), c(bg.2), look.opacity);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
            self.gl.bind_vertex_array(Some(self.vertices));
            if new_text {
                let bytes = std::slice::from_raw_parts(
                    self.quads.as_ptr().cast::<u8>(),
                    size_of_val(self.quads.as_slice()),
                );
                self.gl
                    .buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
            }
        }
        self.draw_background(look);
        self.draw_pictures(split(i32::MIN, BELOW_BACKGROUND));
        self.draw_quads(0, self.backgrounds);
        self.draw_pictures(split(BELOW_BACKGROUND, 0));
        self.draw_quads(self.backgrounds, self.quads.len());
        self.draw_pictures(split(0, i32::MAX));
        uploaded
    }

    fn draw_quads(&self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let gl = &self.gl;
        let start = from as i32 * STRIDE;
        // SAFETY: the context is current and the buffer holds these quads.
        unsafe {
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vertices));
            gl.vertex_attrib_pointer_i32(0, 2, glow::SHORT, STRIDE, start);
            gl.vertex_attrib_pointer_i32(1, 2, glow::UNSIGNED_SHORT, STRIDE, start + 4);
            gl.vertex_attrib_pointer_i32(2, 2, glow::UNSIGNED_SHORT, STRIDE, start + 8);
            gl.vertex_attrib_pointer_i32(3, 1, glow::UNSIGNED_SHORT, STRIDE, start + 12);
            gl.vertex_attrib_pointer_f32(4, 4, glow::UNSIGNED_BYTE, true, STRIDE, start + 16);
            gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, (to - from) as i32);
        }
    }

    // ---- Images ----

    /// Copies new images to the GPU and lets go of those that are gone.
    fn upload(&mut self, frame: &mut Frame) -> Vec<(u64, Arc<Vec<u8>>)> {
        let gone: Vec<u64> = self
            .textures
            .keys()
            .filter(|uid| !frame.images.contains(uid))
            .copied()
            .collect();
        for uid in gone {
            self.spare.extend(self.textures.remove(&uid));
        }
        let mut done = Vec::new();
        for picture in &mut frame.pictures {
            let image = &mut picture.image;
            let Some(data) = image.data.take() else {
                continue;
            };
            if self.textures.contains_key(&image.uid) {
                continue;
            }
            let texture = self.upload_image(image.width, image.height, image.pixels, &data);
            if let Some(texture) = texture {
                self.textures.insert(image.uid, texture);
                done.push((image.uid, data));
            }
        }
        // Two are enough to take turns while a video plays.
        let keep = if frame.pictures.is_empty() { 0 } else { 2 };
        while self.spare.len() > keep {
            let old = self.spare.remove(0);
            // SAFETY: the context is current.
            unsafe { self.gl.delete_texture(old.texture) };
        }
        done
    }

    fn upload_image(&mut self, w: u32, h: u32, pixels: Pixels, data: &[u8]) -> Option<Texture> {
        if w > self.max_texture || h > self.max_texture {
            return None;
        }
        let packed = pixels == Pixels::Rgb && w * 3 <= self.max_texture;
        let converted;
        let data = match (pixels, packed) {
            (Pixels::Rgb, true) => data,
            (Pixels::Rgb, false) => {
                let (rgb, _) = data.as_chunks::<3>();
                converted = rgb
                    .iter()
                    .flat_map(|&[r, g, b]| [r, g, b, 255])
                    .collect::<Vec<_>>();
                &converted
            }
            (Pixels::Rgba, _) => {
                let mut copy = data.to_vec();
                premultiply(&mut copy);
                converted = copy;
                &converted
            }
        };
        let (tex_w, internal, format) = if packed {
            (w * 3, glow::R8 as i32, glow::RED)
        } else {
            (w, glow::RGBA8 as i32, glow::RGBA)
        };
        let fits = |t: &Texture| (t.width, t.height, t.packed) == (w, h, packed);
        // SAFETY: the context is current and `data` covers the whole image.
        unsafe {
            self.gl.active_texture(glow::TEXTURE2);
            let texture = match self.spare.iter().position(fits) {
                Some(i) => {
                    let texture = self.spare.remove(i).texture;
                    self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    tex_sub_image(&self.gl, 0, 0, tex_w, h, format, data);
                    texture
                }
                None => {
                    let texture = self.gl.create_texture().ok()?;
                    self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                    let (min, mag) = if packed {
                        (glow::NEAREST, glow::NEAREST)
                    } else {
                        (glow::LINEAR_MIPMAP_LINEAR, glow::LINEAR)
                    };
                    set_filter(&self.gl, min, mag, glow::CLAMP_TO_EDGE);
                    tex_image(&self.gl, internal, tex_w, h, format, Some(data));
                    texture
                }
            };
            if !packed {
                self.gl.generate_mipmap(glow::TEXTURE_2D);
            }
            Some(Texture {
                texture,
                width: w,
                height: h,
                packed,
            })
        }
    }

    fn draw_pictures<'a>(&self, pictures: impl Iterator<Item = &'a Picture>) {
        let m = self.metrics();
        let (cols, rows) = self.grid_size();
        let mut clipped = false;
        for p in pictures {
            let Some(texture) = self.textures.get(&p.image.uid) else {
                continue;
            };
            if !clipped {
                clipped = true;
                // Nothing may be drawn outside the grid. OpenGL counts from the
                // bottom of the window.
                let height = rows as i32 * m.cell_h;
                let bottom = self.viewport.1 as i32 - self.padding.1 - height;
                // SAFETY: the context is current.
                unsafe {
                    self.gl.enable(glow::SCISSOR_TEST);
                    self.gl
                        .scissor(self.padding.0, bottom, cols as i32 * m.cell_w, height);
                }
            }
            let dest = [
                (p.x + self.padding.0) as f32,
                (p.y + self.padding.1) as f32,
                p.width as f32,
                p.height as f32,
            ];
            let (x, y, w, h) = p.source;
            self.draw_texture(texture, dest, [x as f32, y as f32, w as f32, h as f32], 1.0);
        }
        if clipped {
            // SAFETY: the context is current.
            unsafe { self.gl.disable(glow::SCISSOR_TEST) };
        }
    }

    fn draw_background(&self, look: &Look) {
        let Some(texture) = &self.background else {
            return;
        };
        let (vw, vh) = (self.viewport.0 as f32, self.viewport.1 as f32);
        let (w, h) = (texture.width as f32, texture.height as f32);
        let whole = [0.0, 0.0, w, h];
        let centered = |scale: f32| {
            let (w, h) = (w * scale, h * scale);
            [((vw - w) / 2.0).round(), ((vh - h) / 2.0).round(), w, h]
        };
        let (dest, source) = match look.image_fit {
            Fit::Cover => (centered((vw / w).max(vh / h)), whole),
            Fit::Contain => (centered((vw / w).min(vh / h)), whole),
            Fit::Stretch => ([0.0, 0.0, vw, vh], whole),
            Fit::Center => (centered(1.0), whole),
            Fit::Tile => ([0.0, 0.0, vw, vh], [0.0, 0.0, vw, vh]),
        };
        self.draw_texture(texture, dest, source, look.image_opacity * look.opacity);
    }

    fn draw_texture(&self, texture: &Texture, dest: [f32; 4], source: [f32; 4], opacity: f32) {
        let (gl, p) = (&self.gl, &self.image_program);
        // SAFETY: the context is current.
        unsafe {
            gl.use_program(Some(p.program));
            gl.bind_vertex_array(Some(p.vertices));
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture.texture));
            gl.uniform_4_f32_slice(Some(&p.dest), &dest);
            gl.uniform_4_f32_slice(Some(&p.source), &source);
            gl.uniform_2_f32(Some(&p.size), texture.width as f32, texture.height as f32);
            gl.uniform_1_i32(Some(&p.packed), texture.packed as i32);
            gl.uniform_2_f32(Some(&p.scale), source[2] / dest[2], source[3] / dest[3]);
            gl.uniform_1_f32(Some(&p.opacity), opacity);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }

    // ---- Text ----

    /// Fills the list of rectangles. Returns false if the atlas was replaced
    /// halfway and it has to be done again.
    fn build(&mut self, frame: &Frame, palette: &Palette, look: &Look) -> bool {
        self.quads.clear();
        let m = self.metrics();
        let reverse = frame.reverse_video;
        let screen_bg = if reverse { palette.fg } else { palette.bg };
        let cursor = frame.cursor.filter(|_| look.cursor_on);
        let block = cursor.filter(|_| look.focused && look.cursor_shape == CursorShape::Block);
        let block_index = block.map(|(x, y)| y * frame.cols + x);
        let cursor_w = |x: usize, y: usize| {
            m.cell_w * (1 + frame.cells[y * frame.cols + x].has(flag::WIDE) as i32)
        };
        let padding = self.padding;
        let origin = |x: usize, y: usize| {
            (
                padding.0 + x as i32 * m.cell_w,
                padding.1 + y as i32 * m.cell_h,
            )
        };

        // Backgrounds first, so no glyph is cut off by its neighbour's cell.
        for (y, row) in frame.cells.chunks_exact(frame.cols).enumerate() {
            let mut x = 0;
            while x < row.len() {
                let (_, bg) = colors(&row[x], palette, reverse);
                let start = x;
                while x < row.len() && colors(&row[x], palette, reverse).1 == bg {
                    x += 1;
                }
                // Selections stay visible even if their colour is the default.
                if bg != screen_bg || row[start].has(flag::SELECTED) {
                    let (px, py) = origin(start, y);
                    let w = (x - start) as i32 * m.cell_w;
                    self.quads.push(solid(px, py, w, m.cell_h, bg));
                }
            }
        }
        if let Some((x, y)) = block {
            let (px, py) = origin(x, y);
            self.quads
                .push(solid(px, py, cursor_w(x, y), m.cell_h, palette.cursor));
        }
        self.backgrounds = self.quads.len();

        let mut extras = frame.extras.iter().peekable();
        let mut word = String::new();
        for (y, row) in frame.cells.chunks_exact(frame.cols).enumerate() {
            let first = y * frame.cols;
            let mut x = 0;
            while x < row.len() {
                let cell = &row[x];
                let index = first + x;
                while extras.next_if(|(i, _)| *i < index).is_some() {}
                if cell.ch == ' ' && !cell.has(flag::UNDERLINE | flag::STRIKE) {
                    x += 1;
                    continue;
                }
                let (px, py) = origin(x, y);
                let color = |i: usize, cell: &Cell| {
                    if block_index == Some(i) {
                        palette.cursor_text.unwrap_or(palette.bg)
                    } else {
                        colors(cell, palette, reverse).0
                    }
                };

                // Runs of ASCII are shaped as one, so ligatures can form. The
                // cursor breaks them up to show what is really there.
                let joins = |i: usize, c: &Cell| {
                    c.ch.is_ascii_graphic()
                        && c.extra == 0
                        && !c.has(flag::HIDDEN)
                        && block_index != Some(i)
                        && (c.flags ^ cell.flags) & (flag::BOLD | flag::ITALIC) == 0
                };
                word.clear();
                let mut end = x + 1;
                if joins(index, cell) {
                    word.push(cell.ch);
                    while end < row.len() && joins(first + end, &row[end]) {
                        word.push(row[end].ch);
                        end += 1;
                    }
                } else if cell.ch != ' ' && !cell.has(flag::HIDDEN) {
                    word.push(cell.ch);
                    if let Some((_, extra)) = extras.peek().filter(|(i, _)| *i == index) {
                        word.push_str(&extra.joined);
                    }
                }

                for (i, cell) in row[x..end].iter().enumerate() {
                    if cell.has(flag::UNDERLINE) {
                        let own = extras.peek().filter(|(at, _)| *at == index + i);
                        let own = own.map_or(Color::DEFAULT, |(_, e)| e.underline);
                        let color = resolve(own, color(index + i, cell), palette);
                        let px = px + i as i32 * m.cell_w;
                        underline(&mut self.quads, cell.underline(), px, py, &m, color);
                    }
                }
                if word.chars().count() == 1 && boxdraw::covers(cell.ch) {
                    match self.sprite(SpriteKey::Shape(cell.ch)) {
                        Ok(Some(s)) => self.quads.push(s.quad(px, py, color(index, cell))),
                        Ok(None) => {}
                        Err(AtlasReplaced) => return false,
                    }
                } else if !word.is_empty() {
                    let style = Style {
                        bold: cell.has(flag::BOLD),
                        italic: cell.has(flag::ITALIC),
                    };
                    // Icons may use the next cell too if it is empty.
                    let icon = matches!(cell.ch, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..);
                    let roomy = icon && row.get(x + 1).is_none_or(|next| next.ch == ' ');
                    let cells = 1 + (cell.has(flag::WIDE) || roomy) as u8;
                    for g in self.shape(&word, style, cells).iter() {
                        let sprite = match self.sprite(SpriteKey::Glyph(g.id)) {
                            Ok(sprite) => sprite,
                            Err(AtlasReplaced) => return false,
                        };
                        let Some(s) = sprite else { continue };
                        let color = color(index + g.cell, &row[x + g.cell]);
                        self.quads.push(s.quad(
                            px + g.cell as i32 * m.cell_w + g.x.round() as i32,
                            py - g.y.round() as i32,
                            color,
                        ));
                    }
                }
                for (i, cell) in row[x..end].iter().enumerate() {
                    if cell.has(flag::STRIKE) {
                        let px = px + i as i32 * m.cell_w;
                        let color = color(index + i, cell);
                        self.quads
                            .push(solid(px, py + m.strikeout_y, m.cell_w, m.stroke, color));
                    }
                }
                x = end;
            }
        }

        if let Some((x, y)) = cursor
            && block.is_none()
        {
            let (px, py) = origin(x, y);
            let (w, h, c) = (cursor_w(x, y), m.cell_h, palette.cursor);
            let t = (m.cell_h / 12).max(1);
            let s = m.stroke;
            match look.cursor_shape {
                CursorShape::Bar => self.quads.push(solid(px, py, t, h, c)),
                CursorShape::Underline => self.quads.push(solid(px, py + h - t, w, t, c)),
                // The outline of a block shows that the window isn't focused.
                CursorShape::Block => self.quads.extend([
                    solid(px, py, w, s, c),
                    solid(px, py + h - s, w, s, c),
                    solid(px, py, s, h, c),
                    solid(px + w - s, py, s, h, c),
                ]),
            }
        }
        true
    }

    fn shape(&mut self, word: &str, style: Style, cells: u8) -> Rc<[Placed]> {
        let key = (word.to_owned(), style, cells);
        if let Some(glyphs) = self.words.get(&key) {
            return glyphs.clone();
        }
        if self.words.len() >= MAX_WORDS {
            self.words.clear();
        }
        let glyphs: Rc<[Placed]> = self.fonts.shape(word, style, cells).into();
        self.words.insert(key, glyphs.clone());
        glyphs
    }

    /// Looks up a glyph, drawing it into an atlas the first time.
    fn sprite(&mut self, key: SpriteKey) -> Result<Option<Sprite>, AtlasReplaced> {
        if let Some(&sprite) = self.sprites.get(&key) {
            return Ok(sprite);
        }
        let m = self.metrics();
        let bitmap = match key {
            SpriteKey::Glyph(id) => self.fonts.draw(id),
            SpriteKey::Shape(c) => {
                boxdraw::draw(c, m.cell_w, m.cell_h, m.stroke).map(|data| crate::font::Bitmap {
                    left: 0,
                    top: m.baseline,
                    width: m.cell_w as u32,
                    height: m.cell_h as u32,
                    color: false,
                    data,
                })
            }
        };
        let mut sprite = None;
        if let Some(b) = bitmap {
            let atlas = if b.color {
                &mut self.images
            } else {
                &mut self.masks
            };
            let uv = atlas.insert(&self.gl, b.width, b.height, &b.data);
            if uv.is_none() && atlas.size < self.max_texture.min(4096) {
                let size = atlas.size * 2;
                atlas.allocate(&self.gl, size);
                self.forget_glyphs();
                return Err(AtlasReplaced);
            }
            sprite = uv.map(|uv| Sprite {
                left: b.left,
                top: m.baseline - b.top,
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

impl Sprite {
    fn quad(&self, x: i32, y: i32, color: Rgb) -> Quad {
        Quad {
            pos: [(x + self.left) as i16, (y + self.top) as i16],
            size: self.size,
            uv: self.uv,
            kind: self.kind,
            _pad: 0,
            color: rgba(color),
        }
    }
}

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

fn resolve(c: Color, default: Rgb, palette: &Palette) -> Rgb {
    match c.kind() {
        ColorKind::Default => default,
        ColorKind::Indexed(i) => palette.indexed[i as usize],
        ColorKind::Rgb(r, g, b) => Rgb(r, g, b),
    }
}

/// Foreground and background after palette lookup, reverse, dim and selection.
fn colors(cell: &Cell, palette: &Palette, reverse_video: bool) -> (Rgb, Rgb) {
    let mut fg = resolve(cell.fg, palette.fg, palette);
    let mut bg = resolve(cell.bg, palette.bg, palette);
    if cell.has(flag::REVERSE) != reverse_video {
        std::mem::swap(&mut fg, &mut bg);
    }
    if cell.has(flag::DIM) {
        fg = fg.mix(bg, 100);
    }
    if cell.has(flag::SELECTED) {
        fg = palette
            .selection_fg
            .unwrap_or(if cell.has(flag::REVERSE) { bg } else { fg });
        bg = palette.selection_bg;
    }
    (fg, bg)
}

fn premultiply(data: &mut [u8]) {
    for [r, g, b, a] in data.as_chunks_mut::<4>().0 {
        if *a != 255 {
            for c in [r, g, b] {
                *c = (*c as u16 * *a as u16 / 255) as u8;
            }
        }
    }
}

// SAFETY for these helpers: the context must be current, a texture must be
// bound, and `data` must cover the given size.

unsafe fn set_filter(gl: &glow::Context, min: u32, mag: u32, wrap: u32) {
    for (name, value) in [
        (glow::TEXTURE_MIN_FILTER, min),
        (glow::TEXTURE_MAG_FILTER, mag),
        (glow::TEXTURE_WRAP_S, wrap),
        (glow::TEXTURE_WRAP_T, wrap),
    ] {
        unsafe { gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32) };
    }
}

unsafe fn tex_image(
    gl: &glow::Context,
    internal: i32,
    w: u32,
    h: u32,
    format: u32,
    data: Option<&[u8]>,
) {
    let data = glow::PixelUnpackData::Slice(data);
    let (target, ty) = (glow::TEXTURE_2D, glow::UNSIGNED_BYTE);
    unsafe { gl.tex_image_2d(target, 0, internal, w as i32, h as i32, 0, format, ty, data) };
}

unsafe fn tex_sub_image(
    gl: &glow::Context,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    format: u32,
    data: &[u8],
) {
    let data = glow::PixelUnpackData::Slice(Some(data));
    let (target, ty) = (glow::TEXTURE_2D, glow::UNSIGNED_BYTE);
    let (x, y, w, h) = (x as i32, y as i32, w as i32, h as i32);
    unsafe { gl.tex_sub_image_2d(target, 0, x, y, w, h, format, ty, data) };
}

unsafe fn link_program(
    gl: &glow::Context,
    vertex: &str,
    fragment: &str,
) -> Result<glow::Program, String> {
    let header = if gl.version().is_embedded {
        "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n"
    } else {
        "#version 330 core\n"
    };
    unsafe {
        let program = gl.create_program()?;
        for (kind, source) in [
            (glow::VERTEX_SHADER, vertex),
            (glow::FRAGMENT_SHADER, fragment),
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
    fn resolves_reverse_dim_and_selection() {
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
        let selected = Cell {
            flags: flag::SELECTED,
            ..cell
        };
        assert_eq!(colors(&selected, &p, false), (p.indexed[1], p.selection_bg));
    }

    #[test]
    fn premultiplies_colours() {
        let mut data = [200, 100, 50, 255, 200, 100, 50, 0, 200, 100, 50, 128];
        premultiply(&mut data);
        assert_eq!(data, [200, 100, 50, 255, 0, 0, 0, 0, 100, 50, 25, 128]);
    }
}
