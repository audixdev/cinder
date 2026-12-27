//! The kitty graphics protocol: receiving images and keeping track of where
//! they are shown. <https://sw.kovidgoyal.net/kitty/graphics-protocol/>
//!
//! Animation frames, relative placements and Unicode placeholders are not
//! supported. Programs that ask for them get an error reply.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use super::{Size, Term};

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// Total size of the images kept before the oldest are dropped.
const QUOTA: usize = 320 * 1024 * 1024;
const MAX_SIDE: u32 = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pixels {
    Rgb,
    Rgba,
}

impl Pixels {
    pub fn bytes(self) -> usize {
        match self {
            Pixels::Rgb => 3,
            Pixels::Rgba => 4,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Image {
    /// Our own id, never reused, unlike the program's.
    pub uid: u64,
    /// The program's id; 0 if it gave none.
    id: u32,
    number: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    /// Dropped once the renderer has its own copy.
    pub data: Option<Arc<Vec<u8>>>,
}

impl Image {
    fn size(&self) -> usize {
        self.width as usize * self.height as usize * self.pixels.bytes()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Placement {
    image: u64,
    id: u32,
    line: i64,
    col: usize,
    alt: bool,
    /// Offset inside the first cell, in pixels.
    offset: (u32, u32),
    /// Part of the image to show: x, y, width, height.
    source: (u32, u32, u32, u32),
    /// Requested size in cells; 0 to derive it.
    cells: (u32, u32),
    z: i32,
}

impl Placement {
    /// Size on screen in pixels.
    fn pixels(&self, size: Size) -> (u32, u32) {
        let (w, h) = (self.source.2.max(1), self.source.3.max(1));
        let (cols, rows) = (
            self.cells.0 * size.cell_w as u32,
            self.cells.1 * size.cell_h as u32,
        );
        let scale = |a: u32, b: u32, c: u32| (a as u64 * b as u64 / c as u64).max(1) as u32;
        match (cols, rows) {
            (0, 0) => (w, h),
            (cols, 0) => (cols, scale(h, cols, w)),
            (0, rows) => (scale(w, rows, h), rows),
            both => both,
        }
    }

    /// Cells it covers, counting partly covered ones.
    fn extent(&self, size: Size) -> (usize, usize) {
        let (w, h) = self.pixels(size);
        (
            ((w + self.offset.0) as usize).div_ceil(size.cell_w.max(1)),
            ((h + self.offset.1) as usize).div_ceil(size.cell_h.max(1)),
        )
    }
}

/// An image as it should appear in a frame, in pixels relative to the grid.
#[derive(Clone, Debug)]
pub struct Picture {
    pub image: Image,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub source: (u32, u32, u32, u32),
    pub z: i32,
}

#[derive(Default)]
pub struct Graphics {
    images: Vec<Image>,
    placements: Vec<Placement>,
    next_uid: u64,
    /// A transmission whose chunks are still coming in.
    loading: Option<(Command, Vec<u8>)>,
    /// Buffers to reuse, so that video doesn't allocate for every frame.
    spare: Vec<Vec<u8>>,
    /// Images received so far, for measurements.
    pub received: u64,
}

#[derive(Clone, Debug, Default)]
struct Command {
    keys: HashMap<u8, i64>,
}

impl Command {
    /// Splits a command into its keys and the payload.
    fn parse(data: &[u8]) -> (Command, &[u8]) {
        let split = data.iter().position(|b| *b == b';');
        let (control, payload) = match split {
            Some(at) => (&data[..at], &data[at + 1..]),
            None => (data, &[][..]),
        };
        let mut keys = HashMap::new();
        for pair in control.split(|b| *b == b',') {
            if let [key, b'=', value @ ..] = pair
                && let Ok(text) = std::str::from_utf8(value)
            {
                let letter = value
                    .first()
                    .filter(|_| value.len() == 1 && !value[0].is_ascii_digit());
                let value = letter.map(|l| *l as i64).or_else(|| text.parse().ok());
                if let Some(value) = value {
                    keys.insert(*key, value);
                }
            }
        }
        (Command { keys }, payload)
    }

    fn letter(&self, key: u8, default: u8) -> u8 {
        self.keys.get(&key).map_or(default, |v| *v as u8)
    }

    fn number(&self, key: u8) -> u32 {
        self.keys
            .get(&key)
            .map_or(0, |v| u32::try_from(*v).unwrap_or(0))
    }

    fn has(&self, key: u8) -> bool {
        self.keys.contains_key(&key)
    }
}

type Outcome = Result<(), String>;

impl Term {
    /// Handles an APC string; only graphics commands mean anything to us.
    pub(super) fn apc(&mut self, data: &[u8]) {
        let Some((b'G', data)) = data.split_first() else {
            return;
        };
        let (mut command, payload) = Command::parse(data);

        // Later chunks only say whether more follow; the first has the rest.
        let mut buffer = Vec::new();
        if let Some((first, data)) = self.graphics.loading.take() {
            if command.has(b'a') && command.letter(b'a', b't') == b'd' {
                self.graphics.recycle(data);
            } else {
                let more = command.number(b'm');
                command = first;
                command.keys.insert(b'm', more as i64);
                buffer = data;
            }
        }

        let action = command.letter(b'a', b't');
        if matches!(action, b't' | b'T' | b'q') {
            if buffer.capacity() == 0 {
                buffer = self.graphics.buffer();
            }
            if BASE64.decode_vec(payload, &mut buffer).is_err() {
                return self.answer(&command, Err("EINVAL:bad base64 data".into()));
            }
            // Only data sent inside the escape codes comes in chunks. mpv sets
            // m=1 on shared memory frames too, without ever sending the end.
            let direct = command.letter(b't', b'd') == b'd';
            if direct && command.number(b'm') == 1 {
                if buffer.len() > QUOTA {
                    return self.answer(&command, Err("EFBIG:too much image data".into()));
                }
                self.graphics.loading = Some((command, buffer));
                return;
            }
            let outcome = self.transmit(&mut command, buffer, action);
            return self.answer(&command, outcome);
        }
        match action {
            b'p' => {
                let image = self
                    .graphics
                    .find(command.number(b'i'), command.number(b'I'));
                let outcome = match image {
                    Some(uid) => self.place(&command, uid),
                    None => Err("ENOENT:no such image".into()),
                };
                self.answer(&command, outcome);
            }
            b'd' => self.delete(&command),
            _ => self.answer(&command, Err("ENOTSUP:animation is not supported".into())),
        }
    }

    fn answer(&mut self, command: &Command, outcome: Outcome) {
        let (id, number) = (command.number(b'i'), command.number(b'I'));
        let quiet = command.number(b'q');
        if (id == 0 && number == 0) || quiet >= 2 || (quiet == 1 && outcome.is_ok()) {
            return;
        }
        let mut keys = format!("i={id}");
        if number != 0 {
            keys += &format!(",I={number}");
        }
        if command.number(b'p') != 0 {
            keys += &format!(",p={}", command.number(b'p'));
        }
        let message = outcome.err().unwrap_or_else(|| "OK".into());
        self.reply(&format!("\x1b_G{keys};{message}\x1b\\"));
    }

    fn transmit(&mut self, command: &mut Command, payload: Vec<u8>, action: u8) -> Outcome {
        let (width, height, pixels, data) = self.graphics.load(command, payload)?;
        if action == b'q' {
            self.graphics.recycle(data);
            return Ok(());
        }
        let number = command.number(b'I');
        let mut id = command.number(b'i');
        if number != 0 && id == 0 {
            // The program wants us to choose an id and tell it.
            id = (1..)
                .find(|id| self.graphics.find(*id, 0).is_none())
                .unwrap_or(1);
            command.keys.insert(b'i', id as i64);
        }
        if id != 0 {
            self.graphics.remove_images(|image| image.id == id);
        }
        let graphics = &mut self.graphics;
        graphics.received += 1;
        graphics.next_uid += 1;
        let uid = graphics.next_uid;
        let data = Some(Arc::new(data));
        graphics.images.push(Image {
            uid,
            id,
            number,
            width,
            height,
            pixels,
            data,
        });
        graphics.enforce_quota(uid);
        if action == b'T' {
            self.place(command, uid)
        } else {
            Ok(())
        }
    }

    fn place(&mut self, command: &Command, uid: u64) -> Outcome {
        if command.number(b'U') != 0 || command.has(b'P') {
            return Err("ENOTSUP:only direct placements are supported".into());
        }
        let Some(image) = self.graphics.images.iter().find(|i| i.uid == uid) else {
            return Err("ENOENT:no such image".into());
        };
        let (x, y) = (
            command.number(b'x').min(image.width),
            command.number(b'y').min(image.height),
        );
        let part = |wanted: u32, left: u32| if wanted == 0 { left } else { wanted.min(left) };
        let source = (
            x,
            y,
            part(command.number(b'w'), image.width - x),
            part(command.number(b'h'), image.height - y),
        );
        if source.2 == 0 || source.3 == 0 {
            return Err("EINVAL:nothing of the image to show".into());
        }
        let size = self.size;
        let limit = |n: u32| n.min(MAX_SIDE);
        let placement = Placement {
            image: uid,
            id: command.number(b'p'),
            line: self.scrolled + self.cursor.y as i64,
            col: self.cursor.x,
            alt: self.alt,
            offset: (
                command.number(b'X').min(size.cell_w as u32),
                command.number(b'Y').min(size.cell_h as u32),
            ),
            source,
            cells: (limit(command.number(b'c')), limit(command.number(b'r'))),
            z: command.keys.get(&b'z').map_or(0, |z| *z as i32),
        };
        let opaque = image.pixels == Pixels::Rgb;
        self.graphics.add_placement(placement, opaque, size);
        if command.number(b'C') != 1 {
            let (cols, rows) = placement.extent(size);
            for _ in 1..rows.min(4 * self.size.rows) {
                self.index();
            }
            self.goto_col(self.cursor.x + cols);
        }
        Ok(())
    }

    fn delete(&mut self, command: &Command) {
        let what = command.letter(b'd', b'a');
        let free = what.is_ascii_uppercase();
        let (size, alt, top) = (self.size, self.alt, self.scrolled);
        let bottom = top + size.rows as i64;
        let (id, placement_id) = (command.number(b'i'), command.number(b'p'));
        let (x, y) = (
            command.number(b'x') as i64 - 1,
            command.number(b'y') as i64 - 1,
        );
        let z = command.keys.get(&b'z').map_or(0, |z| *z as i32);
        let cursor = (self.cursor.x as i64, self.cursor.y as i64);
        let numbered = match what.to_ascii_lowercase() {
            b'n' => self.graphics.find(0, command.number(b'I')),
            _ => None,
        };

        let graphics = &mut self.graphics;
        let ids: HashMap<u64, u32> = graphics.images.iter().map(|i| (i.uid, i.id)).collect();
        let covers = |p: &Placement, x: Option<i64>, y: Option<i64>| {
            let (cols, rows) = p.extent(size);
            let col = p.col as i64;
            x.is_none_or(|x| col <= x && x < col + cols as i64)
                && y.is_none_or(|y| p.line <= top + y && top + y < p.line + rows as i64)
        };
        let mut hit = Vec::new();
        graphics.placements.retain(|p| {
            let visible = p.alt == alt && p.line < bottom && p.line + p.extent(size).1 as i64 > top;
            let matched = match what.to_ascii_lowercase() {
                b'a' => visible,
                b'i' => {
                    ids.get(&p.image) == Some(&id) && (placement_id == 0 || p.id == placement_id)
                }
                b'n' => numbered == Some(p.image) && (placement_id == 0 || p.id == placement_id),
                b'c' => visible && covers(p, Some(cursor.0), Some(cursor.1)),
                b'p' => visible && covers(p, Some(x), Some(y)),
                b'q' => visible && p.z == z && covers(p, Some(x), Some(y)),
                b'x' => visible && covers(p, Some(x), None),
                b'y' => visible && covers(p, None, Some(y)),
                b'z' => p.alt == alt && p.z == z,
                _ => false,
            };
            if matched {
                hit.push(p.image);
            }
            !matched
        });
        // Upper case also frees the image, if nothing else shows it.
        if free {
            match what {
                b'I' => hit.extend(graphics.find(id, 0)),
                b'N' => hit.extend(numbered),
                _ => {}
            }
            let shown: Vec<u64> = graphics.placements.iter().map(|p| p.image).collect();
            graphics.remove_images(|i| hit.contains(&i.uid) && !shown.contains(&i.uid));
        }
        graphics.collect();
        if graphics.placements.is_empty() {
            graphics.spare.clear();
        }
    }

    /// Images as they should appear in the current view.
    pub(super) fn pictures(&self) -> Vec<Picture> {
        let size = self.size;
        let top = self.scrolled - self.view as i64;
        let mut out = Vec::new();
        for p in self
            .graphics
            .placements
            .iter()
            .filter(|p| p.alt == self.alt)
        {
            let (width, height) = p.pixels(size);
            let y = (p.line - top) * size.cell_h as i64 + p.offset.1 as i64;
            if y >= (size.rows * size.cell_h) as i64 || y + height as i64 <= 0 {
                continue;
            }
            if let Some(image) = self.graphics.images.iter().find(|i| i.uid == p.image) {
                out.push(Picture {
                    image: image.clone(),
                    x: (p.col * size.cell_w) as i32 + p.offset.0 as i32,
                    y: y as i32,
                    width,
                    height,
                    source: p.source,
                    z: p.z,
                });
            }
        }
        // Stable, so later placements stay on top of earlier ones.
        out.sort_by_key(|p| p.z);
        out
    }
}

impl Graphics {
    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    /// Our ids of all images, shown or not, that the renderer must keep.
    pub fn uids(&self) -> impl Iterator<Item = u64> {
        self.images.iter().map(|i| i.uid)
    }

    /// Lets go of pixels the renderer has copied to the GPU.
    pub fn uploaded(&mut self, uid: u64) {
        if let Some(image) = self.images.iter_mut().find(|i| i.uid == uid) {
            image.data = None;
        }
    }

    pub fn recycle(&mut self, buffer: Vec<u8>) {
        // Not worth keeping without a video playing.
        if self.spare.len() < 2 && !self.placements.is_empty() {
            self.spare.push(buffer);
        }
    }

    fn buffer(&mut self) -> Vec<u8> {
        let mut buffer = self.spare.pop().unwrap_or_default();
        buffer.clear();
        buffer
    }

    fn find(&self, id: u32, number: u32) -> Option<u64> {
        let newest = |test: &dyn Fn(&Image) -> bool| {
            self.images.iter().rev().find(|i| test(i)).map(|i| i.uid)
        };
        if id != 0 {
            newest(&|i| i.id == id)
        } else if number != 0 {
            newest(&|i| i.number == number)
        } else {
            None
        }
    }

    fn remove_images(&mut self, gone: impl Fn(&Image) -> bool) {
        let mut kept = Vec::with_capacity(self.images.len());
        for image in std::mem::take(&mut self.images) {
            if !gone(&image) {
                kept.push(image);
                continue;
            }
            self.placements.retain(|p| p.image != image.uid);
            if let Some(Ok(buffer)) = image.data.map(Arc::try_unwrap)
                && self.spare.len() < 2
            {
                self.spare.push(buffer);
            }
        }
        self.images = kept;
    }

    /// Drops images nothing can show again: no id to refer to, and no placement.
    fn collect(&mut self) {
        let shown: Vec<u64> = self.placements.iter().map(|p| p.image).collect();
        self.remove_images(|i| i.id == 0 && !shown.contains(&i.uid));
    }

    fn enforce_quota(&mut self, newest: u64) {
        let mut total: usize = self.images.iter().map(Image::size).sum();
        while total > QUOTA {
            let shown = |uid: u64| self.placements.iter().any(|p| p.image == uid);
            let old = |i: &&Image| i.uid != newest;
            let victim = self.images.iter().filter(old).find(|i| !shown(i.uid));
            let Some(victim) = victim.or_else(|| self.images.iter().find(old)) else {
                return;
            };
            let (uid, size) = (victim.uid, victim.size());
            total -= size;
            self.remove_images(|i| i.uid == uid);
        }
    }

    fn add_placement(&mut self, new: Placement, opaque: bool, size: Size) {
        let images = &self.images;
        let id_of = |uid: u64| images.iter().find(|i| i.uid == uid).map_or(0, |i| i.id);
        let area = |p: &Placement| {
            let (w, h) = p.pixels(size);
            let x = p.col as i64 * size.cell_w as i64 + p.offset.0 as i64;
            let y = p.line * size.cell_h as i64 + p.offset.1 as i64;
            (x, y, x + w as i64, y + h as i64)
        };
        let b = area(&new);
        self.placements.retain(|old| {
            let replaced = new.id != 0 && old.id == new.id && old.image == new.image;
            // Players like mpv put each frame on top of the last without ever
            // deleting any. Hidden ones that can't be shown again are dropped.
            let a = area(old);
            let hidden = opaque
                && old.alt == new.alt
                && old.z <= new.z
                && old.image != new.image
                && id_of(old.image) == 0
                && b.0 <= a.0
                && b.1 <= a.1
                && b.2 >= a.2
                && b.3 >= a.3;
            !(replaced || hidden)
        });
        self.placements.push(new);
        self.collect();
    }

    /// Moves images along with lines `from..=to` when they scroll without going
    /// to the scrollback. Images pushed out completely are dropped.
    pub(super) fn scroll(&mut self, alt: bool, from: i64, to: i64, by: i64, size: Size) {
        if self.placements.is_empty() {
            return;
        }
        self.placements.retain_mut(|p| {
            let rows = p.extent(size).1 as i64;
            if p.alt != alt || p.line > to || p.line + rows <= from {
                return true;
            }
            p.line += by;
            p.line <= to && p.line + rows > from
        });
        self.collect();
    }

    /// Drops images that lie entirely within these lines.
    pub(super) fn erase(&mut self, alt: bool, from: i64, to: i64, size: Size) {
        if !self.placements.is_empty() {
            self.placements.retain(|p| {
                let end = p.line + p.extent(size).1 as i64;
                p.alt != alt || end <= from || p.line > to
            });
            self.collect();
        }
    }

    /// Gives every image on the primary screen its line after a resize.
    pub(super) fn relocate(&mut self, new_line: impl Fn(i64) -> Option<i64>) {
        self.placements.retain_mut(|p| {
            if p.alt {
                return true;
            }
            let line = new_line(p.line);
            p.line = line.unwrap_or(p.line);
            line.is_some()
        });
        self.collect();
    }

    /// Reads and checks image data, wherever the program put it.
    fn load(
        &mut self,
        command: &Command,
        payload: Vec<u8>,
    ) -> Result<(u32, u32, Pixels, Vec<u8>), String> {
        let (width, height) = (command.number(b's'), command.number(b'v'));
        let pixels = match command.number(b'f') {
            24 => Some(Pixels::Rgb),
            0 | 32 => Some(Pixels::Rgba),
            100 => None,
            other => return Err(format!("EINVAL:unknown format {other}")),
        };
        let compressed = command.letter(b'o', 0) == b'z';
        let expected = match pixels {
            Some(p) => {
                if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
                    return Err("EINVAL:bad image size".into());
                }
                width as usize * height as usize * p.bytes()
            }
            None => 0,
        };
        if expected > QUOTA {
            return Err("EFBIG:image too large".into());
        }

        let medium = command.letter(b't', b'd');
        let data = if medium == b'd' {
            payload
        } else {
            let offset = command.number(b'O') as u64;
            let wanted = match command.number(b'S') as usize {
                0 if compressed || pixels.is_none() => None,
                0 => Some(expected),
                size => Some(size),
            };
            let mut buffer = self.buffer();
            let result = read_medium(medium, &payload, offset, wanted, &mut buffer);
            self.recycle(payload);
            result?;
            buffer
        };
        let data = if compressed {
            let limit = if expected > 0 { expected } else { QUOTA };
            let mut out = self.buffer();
            flate2::read::ZlibDecoder::new(&data[..])
                .take(limit as u64)
                .read_to_end(&mut out)
                .map_err(|e| format!("EINVAL:bad compressed data: {e}"))?;
            out
        } else {
            data
        };
        match pixels {
            Some(pixels) if data.len() >= expected => {
                let mut data = data;
                data.truncate(expected);
                Ok((width, height, pixels, data))
            }
            Some(_) => Err(format!("ENODATA:got {} of {expected} bytes", data.len())),
            None => decode_png(&data),
        }
    }
}

fn decode_png(data: &[u8]) -> Result<(u32, u32, Pixels, Vec<u8>), String> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(QUOTA as u64);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|e| format!("EBADPNG:{e}"))?
        .into_rgba8();
    Ok((
        image.width(),
        image.height(),
        Pixels::Rgba,
        image.into_raw(),
    ))
}

/// Reads image data a program left in a file or in shared memory.
///
/// It is copied rather than mapped: the sender could shrink the object while we
/// use it, and touching a mapping past the end would kill the terminal.
fn read_medium(
    medium: u8,
    name: &[u8],
    offset: u64,
    wanted: Option<usize>,
    out: &mut Vec<u8>,
) -> Outcome {
    let fail = |e: std::io::Error| format!("EBADF:cannot read image data: {e}");
    let mut file = match medium {
        b's' => {
            let rest = name.strip_prefix(b"/").unwrap_or(name);
            if rest.is_empty() || rest.contains(&b'/') || rest.contains(&0) {
                return Err("EINVAL:bad shared memory name".into());
            }
            let flags = rustix::shm::OFlags::RDONLY;
            let fd = rustix::shm::open(name, flags, rustix::shm::Mode::empty());
            let fd = fd.map_err(|e| fail(e.into()))?;
            // The terminal is the one to remove it, which also lets the sender
            // create the next frame under the same name.
            let _ = rustix::shm::unlink(name);
            File::from(fd)
        }
        b'f' | b't' => {
            let path = Path::new(std::ffi::OsStr::from_bytes(name));
            // Resolved first, so a link can't lead to a device or /proc.
            let real = path.canonicalize().map_err(fail)?;
            let forbidden = ["/proc", "/sys", "/dev"]
                .iter()
                .any(|d| real.starts_with(d));
            if (forbidden && !real.starts_with("/dev/shm")) || !real.is_file() {
                return Err("EPERM:not a regular file".into());
            }
            let file = File::open(&real).map_err(fail)?;
            if medium == b't' && is_temporary(&real) {
                let _ = std::fs::remove_file(&real);
            }
            file
        }
        _ => return Err("EINVAL:unknown transmission medium".into()),
    };
    if offset > 0 {
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset)).map_err(fail)?;
    }
    let limit = wanted.unwrap_or(QUOTA).min(QUOTA);
    out.reserve_exact(wanted.map_or(0, |w| w.min(QUOTA)));
    file.take(limit as u64).read_to_end(out).map_err(fail)?;
    Ok(())
}

/// Only files that are clearly meant for this may be deleted for a program.
fn is_temporary(path: &Path) -> bool {
    let named = path.to_string_lossy().contains("tty-graphics-protocol");
    let system = std::env::temp_dir();
    named
        && ["/tmp", "/var/tmp", "/dev/shm"]
            .iter()
            .any(|d| path.starts_with(d))
        || named && path.starts_with(system)
}
