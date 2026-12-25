//! The kitty graphics protocol.
//!
//! Images arrive as APC sequences: `ESC _ G <key=value,...> ; <base64> ESC \`.
//! A payload may be split across several such sequences, chained with `m=1` on
//! every chunk but the last.

//!
//! Images sent in the stream are supported, raw or PNG, compressed or not, shown
//! at once or stored and placed later, at their own size or scaled to a box of
//! cells. Files, shared memory, animation and Unicode placeholders are not, and
//! a program that asks for them is told so, which is how it knows to fall back.

use crate::sixel::Image;
use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

/// What a decoded command asks the terminal to do.
pub enum Command {
    /// Display this image at the cursor.
    Display(Arc<Image>, Placement),
    /// Take images off the screen.
    Delete(Delete),
    /// Nothing to do yet — a chunk was stored, or the command was ignored.
    None,
}

/// How an image is to be shown.
pub struct Placement {
    /// The image and placement ids, when the program named the image.
    pub ids: Option<(u32, u32)>,
    /// The box of cells to scale it to; its own size when neither is set.
    pub columns: Option<u32>,
    pub rows: Option<u32>,
    pub moves_cursor: bool,
    /// The image was sent with this command. If its id was in use, that image
    /// and every placement of it are gone.
    pub sent: bool,
}

pub enum Delete {
    All,
    /// An image id, and one of its placements, or 0 for all of them.
    Id(u32, u32),
}

#[derive(Default)]
pub struct Decoder {
    /// Payload accumulated from `m=1` chunks, with the keys of the first chunk.
    pending: Vec<u8>,
    pending_keys: HashMap<String, String>,
    /// Whether a chunked transfer is under way, even if nothing arrived yet.
    receiving: bool,
    /// Whether a chunk of it came with only `m` and `q`, as the protocol says.
    bare_chunks: bool,
    /// Images kept for placing by id, oldest first.
    stored: Vec<(u32, Arc<Image>)>,
}

/// Payload and pixel-count ceilings, so a malformed stream cannot exhaust memory.
const MAX_PAYLOAD: usize = 32 << 20;
pub const MAX_PIXELS: usize = 16 << 20;
/// Ceilings on stored images; past them the oldest are forgotten.
const MAX_STORED: usize = 64;
const MAX_STORED_BYTES: usize = 64 << 20;

fn parse_keys(s: &str) -> HashMap<String, String> {
    s.split(',')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

fn num(keys: &HashMap<String, String>, k: &str) -> Option<u32> {
    keys.get(k)?.parse().ok()
}

/// The answer to a command, for programs that named the image and did not ask
/// for silence (`q=1` for successes, `q=2` for failures too).
fn reply(keys: &HashMap<String, String>, result: Result<(), &str>) -> String {
    let quiet = num(keys, "q").unwrap_or(0);
    let Some(id) = num(keys, "i").filter(|&i| i > 0) else { return String::new() };
    if quiet >= 2 || (quiet == 1 && result.is_ok()) {
        return String::new();
    }
    let placement = num(keys, "p").filter(|&p| p > 0).map_or(String::new(), |p| format!(",p={p}"));
    format!("\x1b_Gi={id}{placement};{}\x1b\\", result.err().unwrap_or("OK"))
}

impl Decoder {
    /// Feed one APC payload (everything between `ESC _` and `ESC \`). Returns
    /// what to do and what to send back, which is often nothing.
    pub fn feed(&mut self, apc: &[u8]) -> (Command, String) {
        let nothing = (Command::None, String::new());
        // Only `G` is ours; other APC users are left alone.
        let Some(body) = apc.strip_prefix(b"G") else { return nothing };
        let body = std::str::from_utf8(body).unwrap_or("");
        let (control, payload) = body.split_once(';').unwrap_or((body, ""));
        let keys = parse_keys(control);

        // A program stopped halfway through a picture never sends the rest, so
        // a command that is not more of it ends the wait. Later chunks carry
        // only `m` and `q`. Some programs repeat every key instead, which is
        // allowed for as long as they have done so each time.
        let deletes = keys.get("a").is_some_and(|a| a == "d");
        let mut named = keys.iter().filter(|(k, _)| *k != "m" && *k != "q").peekable();
        let bare = named.peek().is_none();
        if self.receiving && !bare && (deletes || self.bare_chunks || named.any(|(k, v)| self.pending_keys.get(k) != Some(v))) {
            self.receiving = false;
            self.pending = Vec::new();
        }
        self.bare_chunks = self.receiving && (bare || self.bare_chunks);

        if deletes {
            return (self.delete(&keys), String::new());
        }

        // Accumulate chunks. `m=1` means more is coming. The action comes from
        // the *first* chunk: a continuation carries only `m`, so reading it
        // from the chunk in hand would turn a display into a transmit.
        let more = num(&keys, "m") == Some(1);
        if !self.receiving {
            self.pending_keys = keys;
        }
        self.receiving = more;
        if self.pending.len() + payload.len() > MAX_PAYLOAD {
            self.pending = Vec::new();
            return nothing;
        }
        self.pending.extend_from_slice(payload.as_bytes());
        if more {
            return nothing;
        }
        let keys = std::mem::take(&mut self.pending_keys);
        let encoded = std::mem::take(&mut self.pending);
        match self.run(&keys, &encoded) {
            Ok(command) => (command, reply(&keys, Ok(()))),
            Err(e) => (Command::None, reply(&keys, Err(e))),
        }
    }

    fn run(&mut self, keys: &HashMap<String, String>, encoded: &[u8]) -> Result<Command, &'static str> {
        let id = num(keys, "i").filter(|&i| i > 0);
        let placement = Placement {
            ids: id.map(|id| (id, num(keys, "p").unwrap_or(0))),
            columns: num(keys, "c").filter(|&n| n > 0),
            rows: num(keys, "r").filter(|&n| n > 0),
            moves_cursor: num(keys, "C") != Some(1),
            sent: keys.get("a").is_some_and(|a| a == "T"),
        };
        if num(keys, "U") == Some(1) {
            return Err("ENOTSUP:Unicode placeholders are not supported");
        }
        match keys.get("a").map_or("t", String::as_str) {
            // Asks whether an image like this would work. It must not appear.
            "q" => decode(keys, encoded).map(|_| Command::None),
            "t" => {
                self.store(id, Arc::new(decode(keys, encoded)?));
                Ok(id.map_or(Command::None, |id| Command::Delete(Delete::Id(id, 0))))
            }
            "T" => {
                let image = Arc::new(decode(keys, encoded)?);
                self.store(id, image.clone());
                Ok(Command::Display(image, placement))
            }
            "p" => {
                let found = self.stored.iter().find(|(i, _)| Some(*i) == id);
                let (_, image) = found.ok_or("ENOENT:no image with that id")?;
                Ok(Command::Display(image.clone(), placement))
            }
            _ => Err("ENOTSUP:animation is not supported"),
        }
    }

    fn store(&mut self, id: Option<u32>, image: Arc<Image>) {
        let Some(id) = id else { return };
        self.stored.retain(|(i, _)| *i != id);
        self.stored.push((id, image));
        let mut bytes: usize = self.stored.iter().map(|(_, i)| i.rgba.len()).sum();
        while self.stored.len() > MAX_STORED || (bytes > MAX_STORED_BYTES && self.stored.len() > 1) {
            bytes -= self.stored.remove(0).1.rgba.len();
        }
    }

    /// Upper-case selectors also forget the image data. Deleting by position or
    /// stacking order is not supported, and leaves everything where it is.
    fn delete(&mut self, keys: &HashMap<String, String>) -> Command {
        let what = keys.get("d").map_or("a", String::as_str);
        match (what, num(keys, "i")) {
            ("a" | "A", _) => {
                if what == "A" {
                    self.stored.clear();
                }
                Command::Delete(Delete::All)
            }
            ("i" | "I", Some(id)) => {
                if what == "I" {
                    self.stored.retain(|(i, _)| *i != id);
                }
                Command::Delete(Delete::Id(id, num(keys, "p").unwrap_or(0)))
            }
            _ => Command::None,
        }
    }
}

fn decode(keys: &HashMap<String, String>, encoded: &[u8]) -> Result<Image, &'static str> {
    if keys.get("t").is_some_and(|t| t != "d") {
        return Err("ENOTSUP:only images sent in the stream are supported");
    }
    let mut bytes = base64_decode(encoded).ok_or("EINVAL:bad base64")?;
    if keys.get("o").is_some_and(|o| o == "z") {
        let mut raw = Vec::new();
        // Stops at the largest image allowed, whatever the data expands to.
        flate2::read::ZlibDecoder::new(&bytes[..]).take(MAX_PIXELS as u64 * 4)
            .read_to_end(&mut raw).map_err(|_| "EINVAL:bad compressed data")?;
        bytes = raw;
    }
    match num(keys, "f").unwrap_or(32) {
        100 => decode_png(&bytes),
        24 => raw_to_rgba(&bytes, keys, 3),
        32 => raw_to_rgba(&bytes, keys, 4),
        _ => None,
    }
    .ok_or("EINVAL:not a usable image")
}

fn raw_to_rgba(bytes: &[u8], keys: &HashMap<String, String>, channels: usize) -> Option<Image> {
    let w = num(keys, "s")?;
    let h = num(keys, "v")?;
    if w == 0 || h == 0 || (w as usize).checked_mul(h as usize)? > MAX_PIXELS {
        return None;
    }
    let need = w as usize * h as usize * channels;
    if bytes.len() < need {
        return None;
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for px in bytes[..need].chunks_exact(channels) {
        rgba.extend_from_slice(&[px[0], px[1], px[2], if channels == 4 { px[3] } else { 255 }]);
    }
    Some(Image::new(w, h, rgba))
}

fn decode_png(bytes: &[u8]) -> Option<Image> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    // PNGs also come with palettes and with 1 to 16 bits a channel. Have them
    // all expanded to 8, which is what the code below reads.
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().ok()?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    if (w as usize).checked_mul(h as usize)? > MAX_PIXELS {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect()
        }
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => {
            data.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()
        }
        _ => return None,
    };
    // The renderers index by width and height, so never hand them less.
    (rgba.len() == w as usize * h as usize * 4).then(|| Image::new(w, h, rgba))
}

/// Standard base64, tolerating padding and whitespace.
fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    #[inline]
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a') as u32 + 26,
            b'0'..=b'9' => (c - b'0') as u32 + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    }
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for &c in input {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}
