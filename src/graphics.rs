//! Pictures in the panes: the Kitty graphics protocol (`kitten icat`, matplotlib's kitty backends), iTerm2's
//! `OSC 1337;File=` (`imgcat`) and Sixel.
//!
//! A pane's I/O thread takes them out of the output before alacritty parses it (`status::Scanner`) and hands them to
//! [`Pictures::take`], which slips cells in where the picture goes, as `commands.rs` does round prompts: one blank cell
//! per row, struck through and with an OSC 8 link that says which row of which picture it is ([`TAG`]). That cell stands
//! for its whole row of the picture. So the picture scrolls, reflows, folds and is cleared with the text round it, and a
//! narrower pane cuts it at its edge instead of wrapping it into pieces. (Struck through, so that alacritty doesn't take
//! the cell for an empty one and drop it when the pane is resized. `render.rs` never draws that line.)
//!
//! What is text on top of a picture stays readable: only blank cells show it.
//!
//! The pixels are worked out on a thread of their own, and are a texture only while the picture is on screen.

use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::term::cell::{Cell, Flags};
use egui::{pos2, vec2, Color32, ColorImage, Painter, Pos2, Rect, TextureFilter, TextureHandle, TextureOptions, Vec2};

/// What the links of a picture's cells begin with; `<placement>:<row>` follows.
pub const TAG: &str = "s-term-image:";

/// The most bytes a picture comes in, and the most pixels it says it has.
const MAX_DATA: usize = 128 << 20;
const MAX_PIXELS: u64 = 64_000_000;
/// The most bytes of pixels kept of a picture (a bigger one is scaled down), and of all those in a pane (the oldest go).
const MAX_PICTURE: usize = 32 << 20;
const MAX_PANE: usize = 200 << 20;
/// The most pictures kept in a pane, however small.
const MAX_IMAGES: usize = 4_000;
const MAX_PLACED: usize = 20_000;
/// The most rows of cells a picture takes: a taller one is scaled down.
const MAX_ROWS: usize = 1000;
/// Seconds out of sight before a picture's texture goes (its pixels stay).
const TEXTURE_KEEP: f64 = 10.0;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs a decoder, which may give up on a broken file with a panic.
pub fn safely<T>(f: impl FnOnce() -> Option<T>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok().flatten()
}

/// The protocol a picture came by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What is between `ESC _ G` and its end.
    Kitty,
    /// What follows `OSC 1337 ;`.
    Iterm,
    /// The numbers after `ESC P`, the `q` and the data.
    Sixel,
}

/// What comes of a picture's bytes: cells to slip into the output, and an answer for the program.
#[derive(Debug, Default, PartialEq)]
pub struct Taken {
    pub place: Vec<u8>,
    pub answer: Option<Vec<u8>>,
}

// ------------------------------------------------------------------------------------------ cells

/// The picture and the row of it that a cell stands for.
pub fn tag_of(cell: &Cell) -> Option<(u64, usize)> {
    if !cell.flags.contains(Flags::STRIKEOUT) {
        return None;
    }
    let link = cell.hyperlink()?;
    let (id, row) = link.uri().strip_prefix(TAG)?.split_once(':')?;
    Some((id.parse().ok()?, row.parse().ok()?))
}

/// Where the cursor goes after a picture.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// On its last row, right of it (Kitty, iTerm2).
    After,
    /// Back where it was.
    Stay,
    /// In the row under it, at its left edge (Sixel), where a prompt that follows covers none of it.
    Under,
}

/// The bytes that make the cells of a picture `cols` by `rows`. They only move the cursor relative to where it is, which
/// nobody knows here, and leave the position a program saved with ESC 7 alone.
fn cells(id: u64, cols: usize, rows: usize, end: End) -> Vec<u8> {
    let mut b = Vec::with_capacity(rows * 48 + 32);
    b.extend_from_slice(b"\x1b[9m");
    for r in 0..rows {
        if r > 0 {
            // ESC D scrolls at the bottom and keeps the column; CUD doesn't scroll, so CUU finds the way back.
            b.extend_from_slice(if end == End::Stay { &b"\x1b[B"[..] } else { &b"\x1bD"[..] });
        }
        let _ = write!(b, "\x1b]8;;{TAG}{id}:{r}\x1b\\ ");
        if cols > 1 {
            // What was under the picture goes.
            let _ = write!(b, "\x1b[{}X", cols - 1);
        }
        b.push(0x08);
    }
    b.extend_from_slice(b"\x1b]8;;\x1b\\\x1b[29m");
    let _ = match end {
        End::After => write!(b, "\x1b[{cols}C"),
        End::Stay if rows > 1 => write!(b, "\x1b[{}A", rows - 1),
        End::Stay => Ok(()),
        End::Under => write!(b, "\x1bD"),
    };
    b
}

/// The pane a picture goes into.
struct Spot {
    cols: usize,
    lines: usize,
    /// A cell in pixels.
    cell: Vec2,
}

impl Spot {
    fn of(size: Option<WindowSize>) -> Self {
        match size {
            Some(s) if s.cell_width > 0 && s.cell_height > 0 => Self { cols: (s.num_cols as usize).max(1), lines: (s.num_lines as usize).max(1), cell: vec2(s.cell_width as f32, s.cell_height as f32) },
            _ => Self { cols: 80, lines: 24, cell: vec2(8.0, 16.0) },
        }
    }
}

/// The part of a picture that shows and how it lies on its cells, in cells.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lay {
    /// From 0 to 1 over the picture.
    uv: Rect,
    /// From the corner of its first cell to the picture's.
    at: Vec2,
    size: Vec2,
}

const WHOLE: Rect = Rect { min: Pos2::ZERO, max: pos2(1.0, 1.0) };

impl Lay {
    /// Scaled down to fit the pane's width, with the cells it takes.
    fn fit(mut self, spot: &Spot) -> (Self, usize, usize) {
        let far = self.at + self.size;
        let k = (spot.cols as f32 / far.x).min(MAX_ROWS as f32 / far.y).min(1.0);
        if k < 1.0 {
            (self.at, self.size) = (self.at * k, self.size * k);
        }
        let far = self.at + self.size;
        // (A hair over a cell, from rounding, isn't another cell.)
        let whole = |v: f32, most: usize| ((v - 0.01).ceil().max(1.0) as usize).min(most);
        (self, whole(far.x, spot.cols), whole(far.y, MAX_ROWS))
    }
}

// ------------------------------------------------------------------------------------------ store

struct Image {
    /// The program's own name for it (Kitty's `i`), and its number (`I`); 0 for none.
    id: u32,
    number: u32,
    dims: (u32, u32),
    /// Its pixels' size: a guess until they are here.
    bytes: usize,
    alt: bool,
    pixels: Option<Arc<ColorImage>>,
    texture: Option<TextureHandle>,
    seen: f64,
}

struct Placed {
    image: u64,
    /// Kitty's `p` and `z`.
    placement: u32,
    z: i32,
    alt: bool,
    lay: Lay,
    cols: usize,
}

/// A pane's pictures and where they were put, oldest first.
#[derive(Default)]
struct Store {
    images: BTreeMap<u64, Image>,
    placed: BTreeMap<u64, Placed>,
    next: u64,
}

impl Store {
    fn insert(&mut self, id: u32, number: u32, dims: (u32, u32), alt: bool) -> u64 {
        // A picture sent again under its name replaces the one before.
        if id != 0 {
            self.images.retain(|_, m| m.id != id);
        }
        self.next += 1;
        let key = self.next;
        let bytes = (dims.0 as usize * dims.1 as usize * 4).min(MAX_PICTURE);
        self.images.insert(key, Image { id, number, dims, bytes, alt, pixels: None, texture: None, seen: 0.0 });
        while self.images.len() > 1 && (self.images.len() > MAX_IMAGES || self.images.values().map(|m| m.bytes).sum::<usize>() > MAX_PANE) {
            self.images.pop_first();
        }
        self.sweep();
        key
    }

    /// Forgets the places of pictures that are gone.
    fn sweep(&mut self) {
        let images = &self.images;
        self.placed.retain(|_, p| images.contains_key(&p.image));
    }

    fn remove(&mut self, key: u64) {
        self.images.remove(&key);
        self.sweep();
    }

    /// Puts a picture down; returns the cells to print.
    fn put(&mut self, image: u64, (placement, z): (u32, i32), alt: bool, lay: Lay, spot: &Spot, end: End) -> Vec<u8> {
        // The same placement again moves it.
        if placement != 0 {
            self.placed.retain(|_, p| p.image != image || p.placement != placement);
        }
        let (lay, cols, rows) = lay.fit(spot);
        let rows = if end == End::Stay { rows.min(spot.lines) } else { rows };
        self.next += 1;
        self.placed.insert(self.next, Placed { image, placement, z, alt, lay, cols });
        if self.placed.len() > MAX_PLACED {
            self.placed.pop_first();
        }
        cells(self.next, cols, rows, end)
    }

    /// The newest picture with this name, or else this number.
    fn find(&self, id: u32, number: u32) -> Option<u64> {
        self.images.iter().rev().find(|(_, m)| if id != 0 { m.id == id } else { number != 0 && m.number == number }).map(|(&k, _)| k)
    }

    /// Kitty's `a=d`. Without the grid at hand "all that is on screen" is all of this screen (the alternate one or the
    /// main one, with its scrollback), and what goes by a place on it isn't known.
    fn delete(&mut self, cmd: &Command, alt: bool) {
        let named: HashSet<u64> = match cmd.delete.to_ascii_lowercase() {
            b'i' => self.images.iter().filter(|(_, m)| cmd.id != 0 && m.id == cmd.id).map(|(&k, _)| k).collect(),
            b'n' => self.find(0, cmd.number).into_iter().collect(),
            b'r' => self.images.iter().filter(|(_, m)| m.id != 0 && (cmd.x..=cmd.y).contains(&m.id)).map(|(&k, _)| k).collect(),
            _ => HashSet::new(),
        };
        let mut touched = named.clone();
        self.placed.retain(|_, p| {
            let goes = match cmd.delete.to_ascii_lowercase() {
                b'a' => p.alt == alt,
                b'z' => p.alt == alt && p.z == cmd.z,
                _ => named.contains(&p.image) && (cmd.placement == 0 || p.placement == cmd.placement),
            };
            if goes {
                touched.insert(p.image);
            }
            !goes
        });
        // A capital frees the picture too, and one without a name can't be asked for again.
        let (free, placed) = (cmd.delete.is_ascii_uppercase(), &self.placed);
        self.images.retain(|k, m| !touched.contains(k) || !(free || m.id == 0) || placed.values().any(|p| p.image == *k));
    }
}

// ------------------------------------------------------------------------------------------ kitty

/// The keys of a Kitty graphics command.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Command {
    /// `a`, or 0 when it isn't said.
    action: u8,
    /// `t`, `f`, `o=z`, `m=1`, `q`.
    medium: u8,
    format: u32,
    zlib: bool,
    more: bool,
    quiet: u32,
    /// `i`, `I`, `p`.
    id: u32,
    number: u32,
    placement: u32,
    /// `s`, `v`: the size of raw pixels; `S`, `O`: which part of a file.
    width: u32,
    height: u32,
    size: u64,
    offset: u64,
    /// The part shown (`x`, `y`, `w`, `h`), the cells it fills (`c`, `r`), and its offset in the first one (`X`, `Y`).
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    cols: u32,
    rows: u32,
    dx: u32,
    dy: u32,
    z: i32,
    /// `C=1`: the cursor stays; `U=1`: shown by placeholder characters.
    still: bool,
    virt: bool,
    /// `d`: what to delete.
    delete: u8,
}

impl Command {
    fn parse(head: &[u8]) -> Self {
        let mut c = Self { medium: b'd', format: 32, delete: b'a', ..Default::default() };
        for pair in head.split(|&b| b == b',') {
            let [key, b'=', value @ ..] = pair else { continue };
            let letter = value.first().copied().unwrap_or(0);
            let text = std::str::from_utf8(value).unwrap_or("");
            let n: u32 = text.parse().unwrap_or(0);
            match key {
                b'a' => c.action = letter,
                b't' => c.medium = letter,
                b'f' => c.format = n,
                b'o' => c.zlib = letter == b'z',
                b'm' => c.more = n == 1,
                b'q' => c.quiet = n,
                b'i' => c.id = n,
                b'I' => c.number = n,
                b'p' => c.placement = n,
                b's' => c.width = n,
                b'v' => c.height = n,
                b'S' => c.size = text.parse().unwrap_or(0),
                b'O' => c.offset = text.parse().unwrap_or(0),
                b'x' => c.x = n,
                b'y' => c.y = n,
                b'w' => c.w = n,
                b'h' => c.h = n,
                b'c' => c.cols = n,
                b'r' => c.rows = n,
                b'X' => c.dx = n,
                b'Y' => c.dy = n,
                b'z' => c.z = text.parse().unwrap_or(0),
                b'C' => c.still = n == 1,
                b'U' => c.virt = n == 1,
                b'd' => c.delete = letter,
                _ => {}
            }
        }
        c
    }

    /// The answer to the program: what it named, and OK or what went wrong. None when it named nothing or asked for quiet.
    fn answer(&self, done: Result<u32, String>) -> Option<Vec<u8>> {
        let quiet_from = if done.is_ok() { 1 } else { 2 };
        if (self.id == 0 && self.number == 0) || self.quiet >= quiet_from {
            return None;
        }
        let (id, text) = done.map_or_else(|e| (self.id, e), |id| (id, "OK".into()));
        let keys: Vec<String> = [("i", id), ("I", self.number), ("p", self.placement)].iter().filter(|(_, n)| *n != 0).map(|(k, n)| format!("{k}={n}")).collect();
        Some(format!("\x1b_G{};{text}\x1b\\", keys.join(",")).into_bytes())
    }

    fn lay(&self, (iw, ih): (u32, u32), spot: &Spot) -> Result<Lay, String> {
        let (x, y) = (self.x.min(iw), self.y.min(ih));
        let part = |asked: u32, left: u32| (if asked == 0 { left } else { asked.min(left) }) as f32;
        let (w, h) = (part(self.w, iw - x), part(self.h, ih - y));
        if w < 1.0 || h < 1.0 {
            return Err("EINVAL:no such part of the picture".into());
        }
        let natural = vec2(w, h) / spot.cell;
        let size = match (self.cols as f32, self.rows as f32) {
            (c, r) if c > 0.0 && r > 0.0 => vec2(c, r),
            (c, _) if c > 0.0 => natural * (c / natural.x),
            (_, r) if r > 0.0 => natural * (r / natural.y),
            _ => natural,
        };
        let (iw, ih) = (iw as f32, ih as f32);
        let uv = Rect::from_min_max(pos2(x as f32 / iw, y as f32 / ih), pos2((x as f32 + w) / iw, (y as f32 + h) / ih));
        // (The offset is within the first cell.)
        let at = (vec2(self.dx as f32, self.dy as f32) / spot.cell).min(vec2(1.0, 1.0));
        Ok(Lay { uv, at, size })
    }
}

/// A file's bytes (Kitty's `t=f` and `t=t`): a regular file only, so that nothing waits on a pipe or a device.
fn read_file(name: &[u8], cmd: &Command) -> Result<Vec<u8>, String> {
    use std::os::unix::ffi::OsStrExt;
    let path = Path::new(std::ffi::OsStr::from_bytes(name)).canonicalize().map_err(|_| "ENOENT:no such file".to_string())?;
    let shm = path.starts_with("/dev/shm");
    if !path.is_file() || ["/proc", "/sys", "/dev"].iter().any(|d| path.starts_with(d)) && !shm {
        return Err("EBADF:not a regular file".into());
    }
    let data = std::fs::File::open(&path).ok().and_then(|f| read_part(f, cmd)).ok_or("EBADF:can't read the file")?;
    if cmd.medium == b't' {
        // Only what was made for this goes: a temporary file with the protocol's name in it.
        let temp = [PathBuf::from("/tmp"), "/var/tmp".into(), "/dev/shm".into(), std::env::temp_dir()];
        let ours = temp.iter().filter_map(|d| d.canonicalize().ok()).any(|d| path.starts_with(d));
        if ours && path.to_string_lossy().contains("tty-graphics-protocol") {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(data)
}

/// A POSIX shared memory object's bytes (`t=s`); it goes once read, as the protocol has it.
fn read_shared(name: &[u8], cmd: &Command) -> Result<Vec<u8>, String> {
    use std::os::fd::FromRawFd;
    let bad = || "EBADF:can't read the shared memory".to_string();
    let name = std::ffi::CString::new(name).map_err(|_| bad())?;
    // SAFETY: `name` is a C string that outlives the call.
    let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDONLY, 0) };
    if fd < 0 {
        return Err(bad());
    }
    // SAFETY: the descriptor was just opened, and nothing else has it. `name` as above.
    let file = unsafe {
        libc::shm_unlink(name.as_ptr());
        std::fs::File::from_raw_fd(fd)
    };
    read_part(file, cmd).ok_or_else(bad)
}

/// The part of `f` that `S` and `O` say, or all of it.
fn read_part(mut f: std::fs::File, cmd: &Command) -> Option<Vec<u8>> {
    if cmd.offset > 0 {
        f.seek(SeekFrom::Start(cmd.offset)).ok()?;
    }
    let most = if cmd.size == 0 { MAX_DATA as u64 } else { cmd.size.min(MAX_DATA as u64) };
    let mut data = Vec::new();
    f.take(most).read_to_end(&mut data).ok()?;
    Some(data)
}

// ------------------------------------------------------------------------------------------ pixels

#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    /// Raw pixels, of 3 or 4 bytes.
    Raw(usize),
    /// A PNG or any other file `image` reads.
    File,
    Sixel,
}

/// A picture as it came, with its size, known before its pixels are.
struct Source {
    data: Vec<u8>,
    form: Form,
    zlib: bool,
    dims: (u32, u32),
}

impl Source {
    fn kitty(cmd: &Command, data: Option<Vec<u8>>) -> Result<Self, String> {
        let data = data.ok_or("EINVAL:bad or too much data")?;
        let data = match cmd.medium {
            b'd' => data,
            b'f' | b't' => read_file(&data, cmd)?,
            b's' => read_shared(&data, cmd)?,
            _ => return Err("EINVAL:unknown medium".into()),
        };
        let bytes = match cmd.format {
            24 => 3,
            32 => 4,
            100 if cmd.zlib => return Self::file(inflate(&data, MAX_DATA).ok_or("EINVAL:bad zlib data")?),
            100 => return Self::file(data),
            _ => return Err("EINVAL:unknown format".into()),
        };
        let dims = (cmd.width, cmd.height);
        if dims.0 == 0 || dims.1 == 0 || dims.0 as u64 * dims.1 as u64 > MAX_PIXELS {
            return Err("EINVAL:bad size".into());
        }
        if !cmd.zlib && data.len() < dims.0 as usize * dims.1 as usize * bytes {
            return Err("ENODATA:too little data for its size".into());
        }
        Ok(Self { data, form: Form::Raw(bytes), zlib: cmd.zlib, dims })
    }

    fn file(data: Vec<u8>) -> Result<Self, String> {
        let dims = safely(|| image::ImageReader::new(Cursor::new(&data[..])).with_guessed_format().ok()?.into_dimensions().ok());
        match dims {
            Some((w, h)) if w > 0 && h > 0 && w as u64 * h as u64 <= MAX_PIXELS => Ok(Self { data, form: Form::File, zlib: false, dims: (w, h) }),
            _ => Err("EBADPNG:can't read the picture".into()),
        }
    }

    fn sixel(data: Vec<u8>) -> Option<Self> {
        let dims = sixel_size(&data)?;
        Some(Self { data, form: Form::Sixel, zlib: false, dims })
    }

    /// Its pixels, scaled down to what is kept, no side over `side`.
    fn decode(self, side: usize) -> Option<ColorImage> {
        let (w, h) = self.dims;
        let pixels = match self.form {
            Form::Raw(bytes) => {
                let need = w as usize * h as usize * bytes;
                let mut data = if self.zlib { inflate(&self.data, need)? } else { self.data };
                if data.len() < need {
                    return None;
                }
                data.truncate(need);
                let rgba = if bytes == 4 { data } else { data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() };
                image::RgbaImage::from_raw(w, h, rgba)?
            }
            Form::File => image::ImageReader::new(Cursor::new(self.data)).with_guessed_format().ok()?.decode().ok()?.into_rgba8(),
            Form::Sixel => sixel_pixels(&self.data, self.dims)?,
        };
        let (w, h) = pixels.dimensions();
        let k = (MAX_PICTURE as f64 / 4.0 / (w as f64 * h as f64)).sqrt().min(side as f64 / w.max(h) as f64);
        let pixels = if k < 1.0 { image::imageops::thumbnail(&pixels, ((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1)) } else { pixels };
        Some(ColorImage::from_rgba_unmultiplied([pixels.width() as usize, pixels.height() as usize], pixels.as_raw()))
    }
}

/// zlib data inflated, `most` bytes of it at most.
fn inflate(data: &[u8], most: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(most as u64).read_to_end(&mut out).ok()?;
    Some(out)
}

/// Base64 in either alphabet; padding and line ends may stand anywhere (pieces joined together have them inside).
fn base64(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in s {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => {
                (acc, bits) = (0, 0);
                continue;
            }
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

// ------------------------------------------------------------------------------------------ sixel

/// The longest side of a Sixel picture, and the most pixels it may paint (it can paint the same ones again and again).
const SIXEL_SIDE: usize = 16_384;
const SIXEL_WORK: usize = 400_000_000;

/// The VT340's first sixteen colours, in percent.
const SIXEL_COLORS: [[usize; 3]; 16] = [[0, 0, 0], [20, 20, 80], [80, 13, 13], [20, 80, 20], [80, 20, 80], [20, 80, 80], [80, 80, 20], [53, 53, 53], [26, 26, 26], [33, 33, 60], [60, 26, 26], [33, 60, 33], [60, 33, 60], [33, 60, 60], [60, 60, 33], [80, 80, 80]];

/// Walks Sixel data. `put` gets each run: its column, its band of six rows, how many columns, which of the six rows, and
/// the colour. Returns the size the data declares (0 for none).
fn sixels(data: &[u8], mut put: impl FnMut(usize, usize, usize, u8, [u8; 3])) -> (usize, usize) {
    let percent = |c: [usize; 3]| c.map(|v| ((v.min(100) * 255 + 50) / 100) as u8);
    let mut colors = vec![[0u8; 3]; 1024];
    for (c, p) in colors.iter_mut().zip(SIXEL_COLORS) {
        *c = percent(p);
    }
    // The numbers from `i` on, apart by `;`.
    let numbers = |i: &mut usize| {
        let (mut p, mut n) = ([0usize; 5], 0);
        loop {
            while let Some(d) = data.get(*i).filter(|d| d.is_ascii_digit()) {
                p[n] = (p[n] * 10 + (d - b'0') as usize).min(1_000_000);
                *i += 1;
            }
            n += 1;
            if n == p.len() || data.get(*i) != Some(&b';') {
                return (p, n);
            }
            *i += 1;
        }
    };
    let (mut x, mut band, mut color, mut size) = (0usize, 0usize, 0usize, (0, 0));
    // The numbers before the `q` say the shape of a pixel and how to fill the ground: pixels are square here, and what
    // isn't painted shows the pane.
    let mut i = data.iter().position(|&b| b == b'q').map_or(0, |q| q + 1);
    while i < data.len() {
        let b = data[i];
        i += 1;
        match b {
            b'"' => {
                let p = numbers(&mut i).0;
                size = (p[2].min(SIXEL_SIDE), p[3].min(SIXEL_SIDE));
            }
            b'#' => {
                let (p, n) = numbers(&mut i);
                color = p[0] % colors.len();
                if n == 5 {
                    colors[color] = if p[1] == 1 { hls(p[2], p[3], p[4]) } else { percent([p[2], p[3], p[4]]) };
                }
            }
            b'!' => {
                let n = numbers(&mut i).0[0].max(1);
                if let Some(c) = data.get(i).filter(|c| (b'?'..=b'~').contains(c)) {
                    put(x, band, n, c - b'?', colors[color]);
                    x = (x + n).min(SIXEL_SIDE);
                    i += 1;
                }
            }
            b'$' => x = 0,
            b'-' => (x, band) = (0, band + 1),
            b'?'..=b'~' => {
                put(x, band, 1, b - b'?', colors[color]);
                x = (x + 1).min(SIXEL_SIDE);
            }
            _ => {}
        }
    }
    size
}

/// Sixel's hue (0 is blue), lightness and saturation as RGB.
fn hls(h: usize, l: usize, s: usize) -> [u8; 3] {
    let (h, l, s) = (((h + 240) % 360) as f32 / 60.0, l.min(100) as f32 / 100.0, s.min(100) as f32 / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r, g, b].map(|v| ((v + l - c / 2.0).clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn sixel_size(data: &[u8]) -> Option<(u32, u32)> {
    let (mut w, mut h) = (0usize, 0usize);
    let said = sixels(data, |x, band, n, bits, _| {
        if bits != 0 {
            w = w.max(x + n);
            h = h.max(band * 6 + 8 - bits.leading_zeros() as usize);
        }
    });
    let (w, h) = (w.max(said.0).min(SIXEL_SIDE), h.max(said.1).min(SIXEL_SIDE));
    (w > 0 && h > 0 && w as u64 * h as u64 <= MAX_PIXELS).then_some((w as u32, h as u32))
}

fn sixel_pixels(data: &[u8], (w, h): (u32, u32)) -> Option<image::RgbaImage> {
    let (w, h) = (w as usize, h as usize);
    let mut px = vec![0u8; w * h * 4];
    let mut left = SIXEL_WORK;
    sixels(data, |x, band, n, bits, [r, g, b]| {
        let (from, to) = (x.min(w), (x + n).min(w));
        left = left.saturating_sub((to - from) * 6);
        for row in (0..6).filter(|r| bits >> r & 1 == 1).map(|r| band * 6 + r).filter(|&y| y < h && left > 0) {
            for p in px[(row * w + from) * 4..(row * w + to) * 4].chunks_exact_mut(4) {
                p.copy_from_slice(&[r, g, b, 255]);
            }
        }
    });
    image::RgbaImage::from_raw(w as u32, h as u32, px)
}

// ------------------------------------------------------------------------------------------ iterm

/// iTerm2's `width=` or `height=` in cells: `12`, `300px`, `50%`; None for `auto`.
fn iterm_span(spec: Option<&str>, cell: f32, whole: usize) -> Option<f32> {
    let spec = spec?.trim();
    let n = |s: &str| s.trim().parse::<f32>().ok().filter(|n| *n > 0.0 && *n < 1e6);
    if let Some(px) = spec.strip_suffix("px") {
        n(px).map(|v| v / cell)
    } else if let Some(part) = spec.strip_suffix('%') {
        n(part).map(|v| v / 100.0 * whole as f32)
    } else {
        n(spec)
    }
}

/// How a picture lies by the arguments of iTerm2's `File=`.
fn iterm_lay(args: &str, dims: (u32, u32), spot: &Spot) -> Lay {
    let arg = |k: &str| args.split(';').find_map(|a| a.strip_prefix(k)?.strip_prefix('='));
    let natural = vec2(dims.0 as f32, dims.1 as f32) / spot.cell;
    let (w, h) = (iterm_span(arg("width"), spot.cell.x, spot.cols), iterm_span(arg("height"), spot.cell.y, spot.lines));
    let size = match (w, h) {
        (Some(w), Some(h)) if arg("preserveAspectRatio") == Some("0") => vec2(w, h),
        (Some(w), Some(h)) => natural * (w / natural.x).min(h / natural.y),
        (Some(w), None) => natural * (w / natural.x),
        (None, Some(h)) => natural * (h / natural.y),
        (None, None) => natural,
    };
    Lay { uv: WHOLE, at: Vec2::ZERO, size }
}

// ------------------------------------------------------------------------------------------ pictures

/// A Kitty picture that comes in pieces: its first command, and its data so far (None once it is broken or too much).
struct Partial {
    cmd: Command,
    data: Option<Vec<u8>>,
}

/// What the I/O thread has in hand.
#[derive(Default)]
struct Loader {
    kitty: Option<Partial>,
    /// iTerm2's `MultipartFile=`: its arguments and data so far.
    iterm: Option<(String, Vec<u8>)>,
    /// To the thread that works the pixels out, once there was a picture.
    work: Option<Sender<(u64, Source)>>,
    /// The alternate screen is up.
    alt: bool,
    /// Names given to the pictures a program only numbered.
    named: u32,
}

/// A piece of a picture on screen: row `part` of placement `id`, whose first cell is at `row` and `col` of the pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub row: usize,
    pub col: usize,
    pub id: u64,
    pub part: usize,
}

/// A pane's pictures, shared by its I/O thread, which takes them in, and the UI, which paints them.
#[derive(Default)]
pub struct Pictures {
    load: Mutex<Loader>,
    store: Arc<Mutex<Store>>,
}

impl Pictures {
    /// Takes the bytes of a picture (or of a command about one) that a program printed.
    pub fn take(&self, kind: Kind, body: Vec<u8>, size: Option<WindowSize>, ctx: &egui::Context) -> Taken {
        let (mut load, spot) = (lock(&self.load), Spot::of(size));
        match kind {
            Kind::Kitty => self.kitty(&mut load, &body, &spot, ctx),
            Kind::Iterm => Taken { place: self.iterm(&mut load, &body, &spot, ctx).unwrap_or_default(), answer: None },
            Kind::Sixel => Taken { place: Source::sixel(body).map(|s| self.show(&mut load, s, End::Under, |dims| Lay { uv: WHOLE, at: Vec2::ZERO, size: vec2(dims.0 as f32, dims.1 as f32) / spot.cell }, &spot, ctx)).unwrap_or_default(), answer: None },
        }
    }

    /// A program changed to the alternate screen or left it. What was on that one is gone with it.
    pub fn alternate(&self, on: bool) {
        lock(&self.load).alt = on;
        if !on {
            let mut s = lock(&self.store);
            s.images.retain(|_, m| !m.alt);
            s.placed.retain(|_, p| !p.alt);
            s.sweep();
        }
    }

    /// A full reset.
    pub fn clear(&self) {
        let mut load = lock(&self.load);
        *load = Loader { work: load.work.take(), named: load.named, ..Default::default() };
        let mut s = lock(&self.store);
        s.images.clear();
        s.placed.clear();
    }

    /// Keeps a picture without a name and puts it down.
    fn show(&self, load: &mut Loader, source: Source, end: End, lay: impl FnOnce((u32, u32)) -> Lay, spot: &Spot, ctx: &egui::Context) -> Vec<u8> {
        let place = {
            let mut s = lock(&self.store);
            let key = s.insert(0, 0, source.dims, load.alt);
            (key, s.put(key, (0, 0), load.alt, lay(source.dims), spot, end))
        };
        self.queue(load, place.0, source, ctx);
        place.1
    }

    /// Has the pixels of picture `key` worked out, on a thread that lives as long as the pane.
    fn queue(&self, load: &mut Loader, key: u64, source: Source, ctx: &egui::Context) {
        let work = load.work.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<(u64, Source)>();
            let (store, ctx) = (self.store.clone(), ctx.clone());
            let _ = std::thread::Builder::new().name("s-term-pictures".into()).spawn(move || {
                for (key, source) in rx {
                    // Replaced before its turn (a video's frames).
                    if !lock(&store).images.contains_key(&key) {
                        continue;
                    }
                    // (Before its first frame egui says 2048, which no graphics card of today stops at.)
                    let side = ctx.input(|i| i.max_texture_side).clamp(8192, SIXEL_SIDE);
                    let pixels = safely(|| source.decode(side));
                    let mut s = lock(&store);
                    match pixels {
                        Some(px) => {
                            if let Some(m) = s.images.get_mut(&key) {
                                m.bytes = px.pixels.len() * 4;
                                m.pixels = Some(Arc::new(px));
                            }
                        }
                        None => s.remove(key),
                    }
                    drop(s);
                    ctx.request_repaint();
                }
            });
            tx
        });
        let _ = work.send((key, source));
    }

    fn kitty(&self, load: &mut Loader, body: &[u8], spot: &Spot, ctx: &egui::Context) -> Taken {
        let cut = body.iter().position(|&b| b == b';').unwrap_or(body.len());
        let next = Command::parse(&body[..cut]);
        // The pieces after the first say `m` and maybe `q`, and some programs the action or the name again. Anything else
        // begins a new picture: the one before was cut off (Ctrl+C).
        let bare = Command { action: 0, more: false, quiet: 0, id: 0, ..next } == Command::parse(b"");
        let mut part = match load.kitty.take().filter(|p| bare && (next.action == 0 || next.action == p.cmd.action) && (next.id == 0 || next.id == p.cmd.id)) {
            Some(mut p) => {
                p.cmd.quiet = p.cmd.quiet.max(next.quiet);
                p
            }
            None => Partial { cmd: next, data: Some(Vec::new()) },
        };
        let piece = base64(body.get(cut + 1..).unwrap_or(&[]));
        if matches!((&part.data, &piece), (Some(a), Some(p)) if a.len() + p.len() <= MAX_DATA) {
            if let (Some(all), Some(p)) = (part.data.as_mut(), piece) {
                all.extend_from_slice(&p);
            }
        } else {
            part.data = None;
        }
        if next.more {
            load.kitty = Some(part);
            return Taken::default();
        }
        let Partial { cmd, data } = part;
        let mut place = Vec::new();
        let end = if cmd.still { End::Stay } else { End::After };
        let done = match cmd.action {
            b'q' => match Source::kitty(&cmd, data) {
                Ok(s) => safely(|| s.decode(SIXEL_SIDE)).map(|_| cmd.id).ok_or_else(|| "EINVAL:can't read the picture".to_string()),
                Err(e) => Err(e),
            },
            0 | b't' | b'T' => match Source::kitty(&cmd, data) {
                Ok(source) => {
                    let id = if cmd.id == 0 && cmd.number != 0 {
                        load.named += 1;
                        0x8000_0000 | load.named
                    } else {
                        cmd.id
                    };
                    let mut done = Ok(id);
                    let key = {
                        let mut s = lock(&self.store);
                        let key = s.insert(id, cmd.number, source.dims, load.alt);
                        if cmd.action == b'T' && !cmd.virt {
                            match cmd.lay(source.dims, spot) {
                                Ok(lay) => place = s.put(key, (cmd.placement, cmd.z), load.alt, lay, spot, end),
                                Err(e) => done = Err(e),
                            }
                        }
                        key
                    };
                    self.queue(load, key, source, ctx);
                    done
                }
                Err(e) => Err(e),
            },
            b'p' => {
                let mut s = lock(&self.store);
                let found = s.find(cmd.id, cmd.number).and_then(|key| Some((key, s.images.get(&key)?.dims, s.images.get(&key)?.id)));
                match found.ok_or_else(|| "ENOENT:no such picture".to_string()).and_then(|(key, dims, id)| Ok((key, id, cmd.lay(dims, spot)?))) {
                    Ok((key, id, lay)) => {
                        if !cmd.virt {
                            place = s.put(key, (cmd.placement, cmd.z), load.alt, lay, spot, end);
                        }
                        Ok(id)
                    }
                    Err(e) => Err(e),
                }
            }
            b'd' => {
                lock(&self.store).delete(&cmd, load.alt);
                return Taken::default();
            }
            b'f' => Err("EINVAL:only a picture's first frame is shown".into()),
            _ => return Taken::default(),
        };
        Taken { place, answer: cmd.answer(done) }
    }

    fn iterm(&self, load: &mut Loader, body: &[u8], spot: &Spot, ctx: &egui::Context) -> Option<Vec<u8>> {
        let (args, data) = if let Some(rest) = body.strip_prefix(b"File=") {
            let colon = rest.iter().position(|&b| b == b':')?;
            (String::from_utf8_lossy(&rest[..colon]).into_owned(), base64(&rest[colon + 1..])?)
        } else if let Some(args) = body.strip_prefix(b"MultipartFile=") {
            load.iterm = Some((String::from_utf8_lossy(args).into_owned(), Vec::new()));
            return None;
        } else if let Some(piece) = body.strip_prefix(b"FilePart=") {
            let piece = base64(piece)?;
            if let Some((_, all)) = load.iterm.as_mut().filter(|(_, all)| all.len() + piece.len() <= MAX_DATA) {
                all.extend_from_slice(&piece);
            }
            return None;
        } else if body == b"FileEnd" {
            load.iterm.take()?
        } else {
            return None;
        };
        // Without `inline=1` it is a download, which S-term leaves alone.
        if !args.split(';').any(|a| a == "inline=1") {
            return None;
        }
        let source = Source::file(data).ok()?;
        let still = args.split(';').any(|a| a == "doNotMoveCursor=1");
        Some(self.show(load, source, if still { End::Stay } else { End::After }, |dims| iterm_lay(&args, dims, spot), spot, ctx))
    }

    /// Paints the pieces of pictures on screen, given by rows from the top. `blank` says whether a cell (row, column) has
    /// nothing in it, so that the picture shows there, and `selected` whether it is selected.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, p: &Painter, origin: Pos2, cell: Vec2, cols: usize, slices: &[Slice], time: f64, tint: Color32, blank: impl Fn(usize, usize) -> bool, selected: impl Fn(usize, usize) -> bool) {
        if slices.is_empty() {
            return;
        }
        let side = p.ctx().input(|i| i.max_texture_side);
        let mut store = lock(&self.store);
        let Store { images, placed, .. } = &mut *store;
        let placed = &*placed;
        let mut from = 0;
        while from < slices.len() {
            let row = slices[from].row;
            let to = from + slices[from..].iter().position(|s| s.row != row).unwrap_or(slices.len() - from);
            let line: Vec<(&Slice, &Placed)> = slices[from..to].iter().filter_map(|s| Some((s, placed.get(&s.id)?))).collect();
            from = to;
            for &(s, put) in &line {
                let Some(image) = images.get_mut(&put.image) else { continue };
                let Some(px) = image.pixels.clone().filter(|px| px.size.iter().all(|&n| n <= side)) else { continue };
                image.seen = time;
                let texture = image.texture.get_or_insert_with(|| {
                    // Smooth also when it is shown much smaller than it is.
                    let smooth = TextureOptions { mipmap_mode: Some(TextureFilter::Linear), ..TextureOptions::LINEAR };
                    p.ctx().load_texture(format!("s-term-picture-{}", put.image), px, smooth)
                }).id();
                let end = (s.col + put.cols).min(cols);
                // The newest picture is on top.
                let shows = |c: usize| (c == s.col || blank(row, c)) && !line.iter().any(|(o, q)| o.id > s.id && (o.col..o.col + q.cols).contains(&c));
                let mut c = s.col;
                while c < end {
                    if !shows(c) {
                        c += 1;
                        continue;
                    }
                    let first = c;
                    while c < end && shows(c) {
                        c += 1;
                    }
                    let Some((r, uv)) = piece(&put.lay, s.part, first - s.col, c - s.col) else { continue };
                    let corner = origin + vec2(s.col as f32 * cell.x, (row as f32 - s.part as f32) * cell.y);
                    let r = Rect::from_min_max(corner + r.min.to_vec2() * cell, corner + r.max.to_vec2() * cell);
                    p.image(texture, r, uv, Color32::WHITE);
                    for c in (first..c).filter(|&c| selected(row, c)) {
                        let cell_rect = Rect::from_min_size(origin + vec2(c as f32 * cell.x, row as f32 * cell.y), cell);
                        p.rect_filled(cell_rect.intersect(r), 0.0, tint);
                    }
                }
            }
        }
    }

    /// Gives back the textures of pictures that haven't been on screen for a while.
    pub fn tidy(&self, time: f64) {
        for m in lock(&self.store).images.values_mut() {
            if m.texture.is_some() && time - m.seen > TEXTURE_KEEP {
                m.texture = None;
            }
        }
    }
}

/// The part of a picture in row `part` of its cells and columns `from..to` of them: where it is, in cells from the
/// corner of its first one, and which part of the picture. None where the cells have none of it.
fn piece(lay: &Lay, part: usize, from: usize, to: usize) -> Option<(Rect, Rect)> {
    let whole = Rect::from_min_size(lay.at.to_pos2(), lay.size);
    let r = whole.intersect(Rect::from_min_max(pos2(from as f32, part as f32), pos2(to as f32, part as f32 + 1.0)));
    if r.width() <= 0.0 || r.height() <= 0.0 {
        return None;
    }
    let uv = |p: Pos2| lay.uv.min + (p - whole.min) / lay.size * lay.uv.size();
    Some((r, Rect::from_min_max(uv(r.min), uv(r.max))))
}

// -------------------------------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::tests::Reader;
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};

    fn b64(s: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in s.chunks(3) {
            let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
            }
        }
        out
    }

    /// A Kitty picture of raw pixels with more `keys`, in two pieces.
    fn kitty(keys: &str, w: usize, h: usize) -> String {
        let data = b64(&vec![200; w * h * 3]);
        let (a, b) = data.split_at(data.len() / 8 * 4);
        format!("\x1b_Ga=T,f=24,s={w},v={h},m=1{keys};{a}\x1b\\\x1b_Gm=0;{b}\x1b\\")
    }

    /// Every cell of a picture in the grid, with its line, its column, and what it stands for.
    fn tags(r: &Reader) -> Vec<(i32, usize, (u64, usize))> {
        let grid = r.term.grid();
        let lines = -(grid.history_size() as i32)..grid.screen_lines() as i32;
        lines.flat_map(move |l| (0..grid.columns()).filter_map(move |c| Some((l, c, tag_of(&grid[Line(l)][Column(c)])?)))).collect()
    }

    fn text(r: &Reader, l: i32) -> String {
        let grid = r.term.grid();
        (0..grid.columns()).map(|c| grid[Line(l)][Column(c)].c).collect::<String>().trim_end().to_string()
    }

    fn take(p: &Pictures, kind: Kind, body: &[u8]) -> Taken {
        p.take(kind, body.to_vec(), None, &egui::Context::default())
    }

    fn answer(p: &Pictures, body: &str) -> Option<String> {
        take(p, Kind::Kitty, body.as_bytes()).answer.map(|a| String::from_utf8(a).unwrap())
    }

    #[test]
    fn a_picture_becomes_cells_however_its_bytes_come() {
        // (Without a size told, a cell is 8 by 16.) 20 by 40 pixels: three columns and rows.
        let s = format!("ab\r\n{}x\r\ny", kitty("", 20, 40));
        for piece in [1, 2, 3, 7, 64, 100, 8192] {
            let mut r = Reader::new(10, 8, 1);
            r.trickle(&s, piece);
            assert_eq!(tags(&r).iter().map(|t| (t.0, t.1, t.2 .1)).collect::<Vec<_>>(), [(1, 0, 0), (2, 0, 1), (3, 0, 2)], "pieces of {piece}");
            // Nothing of its bytes is printed, and the text goes on right of its last row.
            assert_eq!([0, 1, 2, 3, 4].map(|l| text(&r, l)), ["ab", "", "", "   x", "y"], "pieces of {piece}");
            // The text after it isn't struck through, nor a link.
            let after = &r.term.grid()[Line(3)][Column(3)];
            assert!(after.flags.is_empty() && after.hyperlink().is_none());
        }
    }

    #[test]
    fn a_picture_stays_with_its_text() {
        let mut r = Reader::new(10, 6, 1);
        r.trickle(&format!("\x1b[5C{}\r\n", kitty("", 16, 32)), 4096);
        let at = |r: &Reader| tags(r).iter().map(|t| (t.1, t.2 .1)).collect::<Vec<_>>();
        assert_eq!(at(&r), [(5, 0), (5, 1)]);
        // Narrower than where it begins, and back: its cells aren't dropped as empty.
        r.resize(3, 6);
        assert_eq!(at(&r).len(), 2);
        r.resize(10, 6);
        assert_eq!(at(&r), [(5, 0), (5, 1)]);
        // It scrolls into the scrollback, and is erased as text is.
        r.print(&"\r\n".repeat(10));
        assert_eq!(at(&r), [(5, 0), (5, 1)]);
        r.print("\x1b[3J");
        assert!(at(&r).is_empty());
    }

    #[test]
    fn the_cursor_can_stay_and_a_saved_one_is_kept() {
        let mut r = Reader::new(20, 8, 1);
        r.trickle(&format!("\x1b[2;3H\x1b7\x1b[4;6H{}", kitty(",C=1", 16, 40)), 4096);
        assert_eq!(r.term.grid().cursor.point, Point::new(Line(3), Column(5)));
        assert_eq!(tags(&r).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(), [(3, 5), (4, 5), (5, 5)]);
        r.print("\x1b8");
        assert_eq!(r.term.grid().cursor.point, Point::new(Line(1), Column(2)));
    }

    #[test]
    fn questions_are_answered_as_kitty_does() {
        let p = Pictures::default();
        assert_eq!(answer(&p, "i=31,s=1,v=1,a=q,t=d,f=24;AAAA").as_deref(), Some("\x1b_Gi=31;OK\x1b\\"));
        assert!(answer(&p, "i=31,s=9,v=9,a=q,f=24;AAAA").unwrap().contains("i=31;ENODATA"));
        // Quiet: 1 keeps the OKs back, 2 the errors too. Without a name there is nobody to answer.
        assert_eq!(answer(&p, "i=31,s=1,v=1,a=q,f=24,q=1;AAAA"), None);
        assert!(answer(&p, "i=31,s=9,v=9,a=q,f=24,q=1;AAAA").is_some());
        assert_eq!(answer(&p, "i=31,s=9,v=9,a=q,f=24,q=2;AAAA"), None);
        assert_eq!(answer(&p, "s=1,v=1,a=T,f=24;AAAA"), None);
        // One that was only asked about isn't kept; one that was sent can be put down, by its name or its number.
        assert!(answer(&p, "a=p,i=31;").unwrap().contains("ENOENT"));
        assert_eq!(answer(&p, "a=t,i=7,s=1,v=1,f=24;AAAA").as_deref(), Some("\x1b_Gi=7;OK\x1b\\"));
        let put = take(&p, Kind::Kitty, b"a=p,i=7,p=2,c=4,r=2");
        assert_eq!((put.place.is_empty(), put.answer.as_deref()), (false, Some(&b"\x1b_Gi=7,p=2;OK\x1b\\"[..])));
        assert!(answer(&p, "a=t,I=5,s=1,v=1,f=24;AAAA").unwrap().contains(",I=5;OK"));
        assert!(answer(&p, "a=p,I=5;").unwrap().ends_with(",I=5;OK\x1b\\"));
    }

    #[test]
    fn a_picture_cut_off_does_not_spoil_the_next() {
        let p = Pictures::default();
        assert_eq!(take(&p, Kind::Kitty, b"a=T,f=24,s=9,v=9,m=1;AAAA"), Taken::default());
        assert!(!take(&p, Kind::Kitty, b"a=T,f=24,s=1,v=1;AAAA").place.is_empty());
    }

    #[test]
    fn deleting_and_leaving_the_alternate_screen_forget_pictures() {
        let p = Pictures::default();
        let left = |p: &Pictures| {
            let s = lock(&p.store);
            (s.images.len(), s.placed.len())
        };
        take(&p, Kind::Kitty, b"a=T,i=1,f=24,s=1,v=1;AAAA");
        take(&p, Kind::Kitty, b"a=T,i=2,f=24,s=1,v=1;AAAA");
        assert_eq!(left(&p), (2, 2));
        take(&p, Kind::Kitty, b"a=d,d=i,i=1");
        assert_eq!(left(&p), (2, 1));
        take(&p, Kind::Kitty, b"a=d,d=I,i=1");
        assert_eq!(left(&p), (1, 1));
        // What an app in the alternate screen shows and deletes leaves the plots in the scrollback alone.
        p.alternate(true);
        take(&p, Kind::Kitty, b"a=T,i=3,f=24,s=1,v=1;AAAA");
        take(&p, Kind::Kitty, b"a=d");
        assert_eq!(left(&p), (2, 1));
        p.alternate(false);
        assert_eq!(left(&p), (1, 1));
        // Sent again under its name, it takes the place of the one before.
        take(&p, Kind::Kitty, b"a=T,i=2,f=24,s=1,v=1;AAAA");
        assert_eq!(left(&p), (1, 1));
        p.clear();
        assert_eq!(left(&p), (0, 0));
    }

    #[test]
    fn a_temporary_file_is_read_and_goes() {
        let path = std::env::temp_dir().join(format!("tty-graphics-protocol-s-term-test-{}", std::process::id()));
        std::fs::write(&path, [1, 2, 3]).unwrap();
        let ask = |t: char| format!("i=1,a=q,s=1,v=1,f=24,t={t};{}", b64(path.to_string_lossy().as_bytes()));
        assert!(answer(&Pictures::default(), &ask('f')).unwrap().contains("OK") && path.exists());
        assert!(answer(&Pictures::default(), &ask('t')).unwrap().contains("OK") && !path.exists());
        assert!(answer(&Pictures::default(), &format!("i=1,a=q,s=1,v=1,f=24,t=f;{}", b64(b"/dev/zero"))).unwrap().contains("EBADF"));
    }

    #[test]
    fn png_zlib_and_raw_pixels_are_read() {
        let red = image::RgbaImage::from_pixel(30, 20, image::Rgba([255, 0, 0, 255]));
        let mut png = Vec::new();
        red.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let s = Source::file(png.clone()).unwrap();
        assert_eq!(s.dims, (30, 20));
        let px = s.decode(4096).unwrap();
        assert_eq!((px.size, px.pixels[0]), ([30, 20], Color32::from_rgb(255, 0, 0)));
        assert!(Source::file(png[..20].to_vec()).is_err());
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(red.as_raw()).unwrap();
        let s = Source { data: z.finish().unwrap(), form: Form::Raw(4), zlib: true, dims: (30, 20) };
        assert_eq!(s.decode(4096).unwrap().pixels[599], Color32::from_rgb(255, 0, 0));
        // A picture with a side longer than a texture can have is scaled down whole.
        let s = Source { data: vec![9; 400 * 10 * 3], form: Form::Raw(3), zlib: false, dims: (400, 10) };
        assert_eq!(s.decode(100).unwrap().size, [100, 2]);
    }

    #[test]
    fn iterm_pictures_come_whole_or_in_parts() {
        let mut png = Vec::new();
        image::RgbaImage::new(16, 32).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let data = b64(&png);
        let (a, b) = data.split_at(12);
        for (s, rows) in [
            (format!("\x1b]1337;File=inline=1:{data}\x07"), 2),
            (format!("\x1b]1337;File=name=eA==;inline=1;width=4:{data}\x1b\\"), 4),
            (format!("\x1b]1337;MultipartFile=inline=1\x07\x1b]1337;FilePart={a}\x07\x1b]1337;FilePart={b}\x07\x1b]1337;FileEnd\x07"), 2),
            // A download isn't shown.
            (format!("\x1b]1337;File=name=eA==:{data}\x07"), 0),
        ] {
            for piece in [5, 4096] {
                let mut r = Reader::new(20, 10, 1);
                r.trickle(&s, piece);
                assert_eq!(tags(&r).len(), rows, "{}", &s[..40]);
                assert!((0..10).all(|l| text(&r, l).is_empty()));
            }
        }
    }

    #[test]
    fn sixel_is_read() {
        // Two red columns, then in green two more and the row under them all.
        let s = b"0;1q\"1;1;4;7#1;2;100;0;0#2;1;240;50;100#1!2~$#2??~~-!4@".to_vec();
        let s = Source::sixel(s).unwrap();
        assert_eq!(s.dims, (4, 7));
        let px = s.decode(4096).unwrap();
        let (red, green) = (Color32::from_rgb(255, 0, 0), Color32::from_rgb(0, 255, 0));
        assert_eq!((px.pixels[0], px.pixels[3], px.pixels[5 * 4 + 1], px.pixels[6 * 4]), (red, green, red, green));
        // Its cells, with what follows under it.
        let mut r = Reader::new(20, 6, 1);
        r.trickle("a\r\n\x1bPq#1!20~-!20~-!20~\x1b\\b", 3);
        assert_eq!(tags(&r).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(), [(1, 0), (2, 0)]);
        assert_eq!([0, 1, 2, 3].map(|l| text(&r, l)), ["a", "", "", "b"]);
    }

    #[test]
    fn a_picture_wider_than_the_pane_fits_it() {
        let spot = Spot { cols: 80, lines: 24, cell: vec2(8.0, 16.0) };
        let lay = |cmd: &str, dims| Command::parse(cmd.as_bytes()).lay(dims, &spot).unwrap().fit(&spot);
        let (l, cols, rows) = lay("", (1280, 640));
        assert_eq!((l.size, cols, rows), (vec2(80.0, 20.0), 80, 20));
        assert_eq!((lay("", (16, 17)).1, lay("", (16, 17)).2), (2, 2));
        // With one side given the other follows; with both it is stretched. A part of it, moved within its cell.
        assert_eq!(lay("c=10", (160, 160)).0.size, vec2(10.0, 5.0));
        assert_eq!(lay("c=10,r=2", (160, 160)).0.size, vec2(10.0, 2.0));
        let (l, cols, _) = lay("x=8,w=8,X=4", (16, 16));
        assert_eq!((l.uv.min.x, l.uv.max.x, l.size.x, l.at.x, cols), (0.5, 1.0, 1.0, 0.5, 2));
        assert!(Command::parse(b"x=16").lay((16, 16), &spot).is_err());
    }

    #[test]
    fn a_row_of_cells_shows_its_part() {
        let lay = Lay { uv: WHOLE, at: Vec2::ZERO, size: vec2(4.0, 2.5) };
        let (r, uv) = piece(&lay, 2, 1, 3).unwrap();
        assert_eq!(r, Rect::from_min_max(pos2(1.0, 2.0), pos2(3.0, 2.5)));
        assert_eq!(uv, Rect::from_min_max(pos2(0.25, 0.8), pos2(0.75, 1.0)));
        assert!(piece(&lay, 3, 0, 4).is_none() && piece(&lay, 0, 4, 6).is_none());
    }

    #[test]
    fn tiny_pictures_without_end_are_not_all_kept() {
        let mut s = Store::default();
        let last = (0..MAX_IMAGES + 50).map(|_| s.insert(0, 0, (1, 1), false)).last().unwrap();
        assert!(s.images.len() == MAX_IMAGES && s.images.contains_key(&last), "{}", s.images.len());
    }

    #[test]
    fn text_over_a_picture_stays_readable() {
        let (p, ctx) = (Pictures::default(), egui::Context::default());
        p.take(Kind::Kitty, format!("a=T,f=24,s=40,v=16;{}", b64(&[7; 40 * 16 * 3])).into_bytes(), None, &ctx);
        for _ in 0..500 {
            if lock(&p.store).images.values().all(|m| m.pixels.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let id = *lock(&p.store).placed.keys().next().unwrap();
        let painted = |time: f64| {
            let out = ctx.run(Default::default(), |ctx| {
                let painter = ctx.layer_painter(egui::LayerId::background());
                // Text in its third column, and its last one is past the pane's edge.
                p.paint(&painter, Pos2::ZERO, vec2(8.0, 16.0), 4, &[Slice { row: 0, col: 0, id, part: 0 }], time, Color32::RED, |_, c| c != 2, |_, _| false);
            });
            out.shapes.iter().filter(|s| matches!(s.shape, egui::Shape::Mesh(_))).map(|s| s.shape.visual_bounding_rect().x_range()).collect::<Vec<_>>()
        };
        assert_eq!(painted(1.0), [egui::Rangef::new(0.0, 16.0), egui::Rangef::new(24.0, 32.0)]);
        assert!(lock(&p.store).images.values().all(|m| m.texture.is_some()));
        p.tidy(1.0 + TEXTURE_KEEP * 2.0);
        assert!(lock(&p.store).images.values().all(|m| m.texture.is_none()));
    }

    #[test]
    fn garbage_is_survived() {
        let (p, mut seed) = (Pictures::default(), 7u32);
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize
        };
        let keys = ["a=T", "a=p", "a=d", "d=R", "f=24", "f=100", "f=32", "s=3", "v=2", "s=4294967295", "v=4294967295", "o=z", "m=1", "i=1", "I=2", "p=3", "c=4294967295", "r=1", "x=1", "w=9", "X=99", "C=1", "t=f", "=", "z=-5", ""];
        let sixel = b"\"#!$-;0123456789?@~}q\n ";
        let mut r = Reader::new(20, 10, 1);
        for _ in 0..3000 {
            let head = (0..next() % 8).map(|_| keys[next() % keys.len()]).collect::<Vec<_>>().join(",");
            let data: String = (0..next() % 40).map(|_| b"AAAAgz=/+9 !"[next() % 12] as char).collect();
            take(&p, Kind::Kitty, format!("{head};{data}").as_bytes());
            let body: String = (0..next() % 40).map(|_| sixel[next() % sixel.len()] as char).collect();
            r.trickle(&format!("\x1bP{body}\x1b\\\x1b_G{head};{data}\x1b\\\x1b]1337;File=inline=1;width={data}:{data}\x07"), 9);
        }
        assert!(lock(&p.store).images.values().map(|m| m.bytes).sum::<usize>() <= MAX_PANE);
    }
}
