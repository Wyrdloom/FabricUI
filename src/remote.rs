//! A UI drawn in one place and shown in another (a remote screen): `FrameEncoder` turns each frame's output into bytes
//! where the UI runs, sending only what changed since the frame before, and `FrameDecoder` turns them back into what a
//! `UiRenderer` draws (`prepare_with_updates`), wherever it shows. The glyph atlas goes over as updates of the regions
//! that changed, and images loaded with `Context::load_image` once each, so the showing side needs no fonts.
//!
//! The bytes, little-endian:
//! - `FUIR` and the format's version (1 byte);
//! - the screen's size in points and its pixels per point (3 × f32);
//! - flags (1 byte: 1 a text field has focus, 2 the IME is on, 4 a link was opened, 8 text was copied), the cursor
//!   (1 byte), then the IME's rect (4 × f32), the link and the copied text (each a u32 length and UTF-8) when flagged;
//! - the quads: their count, how many at the start and at the end are as they were (3 × u32), then those between, as
//!   `Quad`s (64 bytes each);
//! - the draw commands, all of them: a count, then each one's clip (4 × f32), texture and quad range (3 × u32);
//! - atlas updates: a count (1 byte), then each as `AtlasUpdate::to_bytes` writes it;
//! - images: the ids freed (a count, then u32s), then those new (a count, then each one's id, width and height, and
//!   its RGBA bytes).
//!
//! The two sides must see every message, in order: the decoder keeps what the encoder sent before.

use crate::context::{CursorIcon, FrameOutput, ImageData, ImeOutput, LoadedImages};
use crate::geom::{Rect, vec2};
use crate::input::Key;
use crate::paint::{DrawCmd, Quad, TextureId};
use crate::text::{AtlasHeld, AtlasUpdate, Fonts};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const MAGIC: &[u8; 4] = b"FUIR";
/// The bytes' format, written after `FUIR`. The two sides must use the same one: a decoder refuses another, so a
/// side that shows frames from elsewhere (a browser) can check it first and say which side needs updating.
pub const VERSION: u8 = 1;
const QUAD: usize = std::mem::size_of::<Quad>();

const CURSORS: [CursorIcon; 9] = [
    CursorIcon::Default,
    CursorIcon::PointingHand,
    CursorIcon::Text,
    CursorIcon::ResizeHorizontal,
    CursorIcon::ResizeVertical,
    CursorIcon::ResizeNwSe,
    CursorIcon::ResizeNeSw,
    CursorIcon::Grab,
    CursorIcon::Grabbing,
];

/// What changed in a frame besides its drawing, for the showing side to act on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameState {
    /// The screen's size in points, and its pixels per point, as the frame was drawn for.
    pub size: [f32; 2],
    pub pixels_per_point: f32,
    /// A text field has focus (show the keyboard, on a phone), and where its caret is when the IME is on.
    pub wants_keyboard: bool,
    pub ime: Option<Rect>,
    pub cursor: CursorIcon,
    /// A link opened this frame, and text copied this frame.
    pub open_url: Option<String>,
    pub copied_text: Option<String>,
}

/// Where the UI runs: each frame's output as bytes.
#[derive(Default)]
pub struct FrameEncoder {
    quads: Vec<Quad>,
    cmds: Vec<DrawCmd>,
    state: FrameState,
    held: Option<AtlasHeld>,
    images: BTreeSet<u32>,
    /// The longest side an image is sent at (0: as it is); a larger one is scaled down to it.
    pub max_image_side: u32,
    sent: bool,
}

impl FrameEncoder {
    pub fn new() -> FrameEncoder {
        FrameEncoder { max_image_side: 2048, ..FrameEncoder::default() }
    }

    /// The frame `out` (drawn for `size` points at `pixels_per_point`) as bytes, or None when it shows just what the
    /// last one did. `fonts` are the context's, for their atlas.
    pub fn encode(&mut self, out: &FrameOutput, fonts: &mut Fonts, size: [f32; 2], pixels_per_point: f32) -> Option<Vec<u8>> {
        let state = FrameState {
            size,
            pixels_per_point,
            wants_keyboard: out.wants_keyboard,
            ime: out.ime.as_ref().map(|i: &ImeOutput| i.rect),
            cursor: out.cursor,
            open_url: out.open_url.clone(),
            copied_text: out.copied_text.clone(),
        };
        let update = fonts.atlas_mut().update_since(self.held).filter(|u| !u.data.is_empty() || u.is_whole());
        let ids: BTreeSet<u32> = out.images.keys().copied().collect();
        let quads_same = bytemuck::cast_slice::<Quad, u8>(&self.quads) == bytemuck::cast_slice::<Quad, u8>(&out.quads);
        if self.sent && quads_same && self.cmds == out.cmds && self.state == state && update.is_none() && ids == self.images {
            return None;
        }
        let mut b = Vec::with_capacity(64 + out.quads.len().min(4096) * QUAD);
        b.extend_from_slice(MAGIC);
        b.push(VERSION);
        for v in [size[0], size[1], pixels_per_point] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let flags = u8::from(state.wants_keyboard) | (u8::from(state.ime.is_some()) << 1) | (u8::from(state.open_url.is_some()) << 2) | (u8::from(state.copied_text.is_some()) << 3);
        b.push(flags);
        b.push(CURSORS.iter().position(|c| *c == state.cursor).unwrap_or(0) as u8);
        if let Some(r) = state.ime {
            for v in [r.min.x, r.min.y, r.max.x, r.max.y] {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        for text in [&state.open_url, &state.copied_text].into_iter().flatten() {
            put_bytes(&mut b, text.as_bytes());
        }
        // The quads: those at the start and end that are as they were, and the rest
        let (old, new) = (bytemuck::cast_slice::<Quad, [u8; QUAD]>(&self.quads), bytemuck::cast_slice::<Quad, [u8; QUAD]>(&out.quads));
        let start = if self.sent { old.iter().zip(new).take_while(|(a, b)| a == b).count() } else { 0 };
        let end = if self.sent { old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count() } else { 0 };
        for v in [new.len(), start, end] {
            b.extend_from_slice(&(v as u32).to_le_bytes());
        }
        b.extend_from_slice(bytemuck::cast_slice(&out.quads[start..new.len() - end]));
        b.extend_from_slice(&(out.cmds.len() as u32).to_le_bytes());
        for c in &out.cmds {
            for v in [c.clip.min.x, c.clip.min.y, c.clip.max.x, c.clip.max.y] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            for v in [c.texture.0, c.quads.start, c.quads.end] {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        // The atlas's changes
        b.push(u8::from(update.is_some()));
        if let Some(u) = &update {
            b.extend_from_slice(&u.to_bytes());
            self.held = Some(u.held());
        }
        // Images freed, and new ones
        let freed: Vec<u32> = self.images.difference(&ids).copied().collect();
        b.extend_from_slice(&(freed.len() as u32).to_le_bytes());
        for id in &freed {
            b.extend_from_slice(&id.to_le_bytes());
        }
        let added: Vec<u32> = ids.difference(&self.images).copied().collect();
        b.extend_from_slice(&(added.len() as u32).to_le_bytes());
        for id in &added {
            let image = scaled(&out.images[id], self.max_image_side);
            b.extend_from_slice(&id.to_le_bytes());
            // (Just the bytes its size says, which the decoder checks; with fewer than that, or
            // more than a length here holds, it goes as no picture, as a renderer draws it)
            let need = image.width as u64 * image.height as u64 * 4;
            let (width, height, rgba) = if need <= u32::MAX as u64 && need <= image.rgba.len() as u64 { (image.width, image.height, &image.rgba[..need as usize]) } else { (0, 0, &[][..]) };
            b.extend_from_slice(&width.to_le_bytes());
            b.extend_from_slice(&height.to_le_bytes());
            put_bytes(&mut b, rgba);
        }
        self.quads = out.quads.clone();
        self.cmds = out.cmds.clone();
        self.state = state;
        self.images = ids;
        self.sent = true;
        Some(b)
    }
}

fn put_bytes(b: &mut Vec<u8>, bytes: &[u8]) {
    b.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    b.extend_from_slice(bytes);
}

/// `image` with no side longer than `most` (0: as it is), scaled down by sampling.
fn scaled(image: &ImageData, most: u32) -> std::borrow::Cow<'_, ImageData> {
    let longest = image.width.max(image.height);
    if most == 0 || longest <= most || (image.rgba.len() as u64) < image.width as u64 * image.height as u64 * 4 {
        return std::borrow::Cow::Borrowed(image);
    }
    let (w, h) = ((image.width as u64 * most as u64 / longest as u64).max(1) as u32, (image.height as u64 * most as u64 / longest as u64).max(1) as u32);
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        let sy = (y as u64 * image.height as u64 / h as u64) as u32;
        for x in 0..w {
            let sx = (x as u64 * image.width as u64 / w as u64) as u32;
            let at = (sy as usize * image.width as usize + sx as usize) * 4;
            rgba.extend_from_slice(&image.rgba[at..at + 4]);
        }
    }
    std::borrow::Cow::Owned(ImageData { width: w, height: h, rgba })
}

/// Why bytes couldn't be read as a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameError(pub &'static str);

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "A remote frame couldn't be read: {}.", self.0)
    }
}

impl std::error::Error for FrameError {}

/// The most the images a decoder keeps may hold together.
pub const MOST_IMAGE_BYTES: u64 = 512 * 1024 * 1024;
/// The most images a decoder keeps, whatever their size.
pub const MOST_IMAGES: usize = 65_536;

/// Where the UI shows: each frame back from its bytes.
#[derive(Default)]
pub struct FrameDecoder {
    output: FrameOutput,
    images: BTreeMap<u32, Arc<ImageData>>,
}

/// A frame read: what to draw (with the images it uses), the atlas's updates in order, and the rest.
pub struct Decoded<'a> {
    pub output: &'a FrameOutput,
    pub atlas_updates: Vec<AtlasUpdate>,
    pub state: FrameState,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], FrameError> {
        let out = self.b.get(self.at..self.at.checked_add(n).ok_or(FrameError("a length is out of reach"))?).ok_or(FrameError("it's cut short"))?;
        self.at += n;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8, FrameError> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, FrameError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap_or_default()))
    }
    fn f32(&mut self) -> Result<f32, FrameError> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap_or_default()))
    }
    fn rect(&mut self) -> Result<Rect, FrameError> {
        let (a, b, c, d) = (self.f32()?, self.f32()?, self.f32()?, self.f32()?);
        Ok(Rect::from_min_max(vec2(a, b), vec2(c, d)))
    }
    fn bytes(&mut self) -> Result<&'a [u8], FrameError> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn text(&mut self) -> Result<String, FrameError> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| FrameError("its text isn't UTF-8"))
    }
}

impl FrameDecoder {
    pub fn new() -> FrameDecoder {
        FrameDecoder::default()
    }

    /// Reads the next frame's bytes, on top of the frames before.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Decoded<'_>, FrameError> {
        let mut r = Reader { b: bytes, at: 0 };
        if r.take(4)? != MAGIC {
            return Err(FrameError("it isn't one"));
        }
        if r.u8()? != VERSION {
            return Err(FrameError("it's of another version"));
        }
        let size = [r.f32()?, r.f32()?];
        let pixels_per_point = r.f32()?;
        let flags = r.u8()?;
        let cursor = CURSORS.get(r.u8()? as usize).copied().unwrap_or_default();
        let ime = if flags & 2 != 0 { Some(r.rect()?) } else { None };
        let open_url = if flags & 4 != 0 { Some(r.text()?) } else { None };
        let copied_text = if flags & 8 != 0 { Some(r.text()?) } else { None };
        let (count, start, end) = (r.u32()? as usize, r.u32()? as usize, r.u32()? as usize);
        let old = &self.output.quads;
        if start.checked_add(end).is_none_or(|kept| kept > count || kept > old.len()) {
            return Err(FrameError("it keeps more quads than there were"));
        }
        let middle = r.take((count - start - end).checked_mul(QUAD).ok_or(FrameError("too many quads"))?)?;
        let mut quads = Vec::with_capacity(count);
        quads.extend_from_slice(&old[..start]);
        quads.extend(middle.as_chunks::<QUAD>().0.iter().map(|q| bytemuck::pod_read_unaligned::<Quad>(q)));
        quads.extend_from_slice(&old[old.len() - end..]);
        let n = r.u32()? as usize;
        let mut cmds = Vec::with_capacity(n.min(65_536));
        for _ in 0..n {
            let clip = r.rect()?;
            let (texture, from, to) = (r.u32()?, r.u32()?, r.u32()?);
            if from > to || to as usize > quads.len() {
                return Err(FrameError("a command draws quads there aren't"));
            }
            cmds.push(DrawCmd { clip, texture: TextureId(texture), quads: from..to });
        }
        let mut atlas_updates = Vec::new();
        for _ in 0..r.u8()? {
            let (update, used) = AtlasUpdate::from_bytes(&r.b[r.at..]).ok_or(FrameError("an atlas update is damaged"))?;
            r.at += used;
            atlas_updates.push(update);
        }
        // Images let go and added: read whole first, and kept only once the frame is (a damaged one changes nothing)
        let mut freed = Vec::new();
        for _ in 0..r.u32()? {
            freed.push(r.u32()?);
        }
        let mut added = Vec::new();
        for _ in 0..r.u32()? {
            let (id, width, height) = (r.u32()?, r.u32()?, r.u32()?);
            let rgba = r.bytes()?.to_vec();
            if rgba.len() as u64 != width as u64 * height as u64 * 4 {
                return Err(FrameError("an image's size isn't its pixels'"));
            }
            added.push((id, Arc::new(ImageData { width, height, rgba })));
        }
        let mut images = self.images.clone();
        for id in freed {
            images.remove(&id);
        }
        images.extend(added);
        // (No more than a screen ever needs: one sending image after image is refused, not kept without end)
        if images.len() > MOST_IMAGES || images.values().map(|i| i.rgba.len() as u64).sum::<u64>() > MOST_IMAGE_BYTES {
            return Err(FrameError("its images are more than a screen holds"));
        }
        self.images = images;
        self.output = FrameOutput { quads, cmds, images: LoadedImages::new(self.images.clone()), ..FrameOutput::default() };
        let state = FrameState { size, pixels_per_point, wants_keyboard: flags & 1 != 0, ime, cursor, open_url, copied_text };
        Ok(Decoded { output: &self.output, atlas_updates, state })
    }
}

/// The key a browser's `KeyboardEvent.key` names, when the UI has it (a character by the key it's typed with, as the
/// shortcuts take them).
pub fn web_key(key: &str) -> Option<Key> {
    use Key::*;
    let k = match key {
        "ArrowLeft" => Left,
        "ArrowRight" => Right,
        "ArrowUp" => Up,
        "ArrowDown" => Down,
        "Home" => Home,
        "End" => End,
        "PageUp" => PageUp,
        "PageDown" => PageDown,
        "Insert" => Insert,
        "Backspace" => Backspace,
        "Delete" => Delete,
        "Enter" => Enter,
        "Escape" => Escape,
        "Tab" => Tab,
        " " => Space,
        "ContextMenu" => ContextMenu,
        _ => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return match key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
                    Some(n @ 1..=24) => Key::function(n),
                    _ => None,
                };
            };
            return Key::from_char(c);
        }
    };
    Some(k)
}

/// The `KeyboardEvent.key` a browser would send for `key`, the reverse of `web_key`: for a UI drawn
/// elsewhere (a remote screen) that's sent this UI's keys. Letters are their lower case, as typed
/// without Shift.
pub fn to_web_key(key: Key) -> &'static str {
    use Key::*;
    match key {
        Left => "ArrowLeft",
        Right => "ArrowRight",
        Up => "ArrowUp",
        Down => "ArrowDown",
        Home => "Home",
        End => "End",
        PageUp => "PageUp",
        PageDown => "PageDown",
        Insert => "Insert",
        Backspace => "Backspace",
        Delete => "Delete",
        Enter => "Enter",
        Escape => "Escape",
        Tab => "Tab",
        Space => " ",
        ContextMenu => "ContextMenu",
        A => "a",
        B => "b",
        C => "c",
        D => "d",
        E => "e",
        F => "f",
        G => "g",
        H => "h",
        I => "i",
        J => "j",
        K => "k",
        L => "l",
        M => "m",
        N => "n",
        O => "o",
        P => "p",
        Q => "q",
        R => "r",
        S => "s",
        T => "t",
        U => "u",
        V => "v",
        W => "w",
        X => "x",
        Y => "y",
        Z => "z",
        Num0 => "0",
        Num1 => "1",
        Num2 => "2",
        Num3 => "3",
        Num4 => "4",
        Num5 => "5",
        Num6 => "6",
        Num7 => "7",
        Num8 => "8",
        Num9 => "9",
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        F13 => "F13",
        F14 => "F14",
        F15 => "F15",
        F16 => "F16",
        F17 => "F17",
        F18 => "F18",
        F19 => "F19",
        F20 => "F20",
        F21 => "F21",
        F22 => "F22",
        F23 => "F23",
        F24 => "F24",
        Minus => "-",
        Equals => "=",
        Plus => "+",
        Comma => ",",
        Period => ".",
        Slash => "/",
        Backslash => "\\",
        Semicolon => ";",
        Quote => "'",
        Backquote => "`",
        BracketLeft => "[",
        BracketRight => "]",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(x: f32) -> Quad {
        Quad { rect: [x, 0.0, x + 1.0, 1.0], color: [1.0; 4], ..Quad::default() }
    }

    fn frame(quads: Vec<Quad>) -> FrameOutput {
        let n = quads.len() as u32;
        FrameOutput { quads, cmds: vec![DrawCmd { clip: Rect::from_min_max(vec2(0.0, 0.0), vec2(10.0, 10.0)), texture: TextureId::FONT, quads: 0..n }], ..FrameOutput::default() }
    }

    #[test]
    fn a_frame_comes_back_as_it_was_drawn_sending_only_what_changed() {
        let mut fonts = crate::text::test_fonts();
        let (mut enc, mut dec) = (FrameEncoder::new(), FrameDecoder::new());
        let first = frame((0..100).map(|i| quad(i as f32)).collect());
        let bytes = enc.encode(&first, &mut fonts, [800.0, 600.0], 2.0).unwrap();
        {
            let d = dec.decode(&bytes).unwrap();
            assert_eq!(bytemuck::cast_slice::<Quad, u8>(&d.output.quads), bytemuck::cast_slice::<Quad, u8>(&first.quads));
            assert_eq!(d.output.cmds, first.cmds);
            assert_eq!((d.state.size, d.state.pixels_per_point), ([800.0, 600.0], 2.0));
            assert_eq!(d.atlas_updates.len(), 1, "the atlas whole, first");
            assert!(d.atlas_updates[0].is_whole());
        }
        // The same again: nothing to send
        assert!(enc.encode(&first, &mut fonts, [800.0, 600.0], 2.0).is_none());
        // One quad changed, one added in the middle: only those go, and it comes back whole
        let mut second: Vec<Quad> = first.quads.clone();
        second[50] = quad(500.0);
        second.insert(51, quad(501.0));
        let second = FrameOutput { copied_text: Some(String::from("copied")), cursor: CursorIcon::Text, ..frame(second) };
        let bytes = enc.encode(&second, &mut fonts, [800.0, 600.0], 2.0).unwrap();
        assert!(bytes.len() < 4 * QUAD + 200, "only the changed quads: {} bytes", bytes.len());
        let d = dec.decode(&bytes).unwrap();
        assert_eq!(bytemuck::cast_slice::<Quad, u8>(&d.output.quads), bytemuck::cast_slice::<Quad, u8>(&second.quads));
        assert!(d.atlas_updates.is_empty());
        assert_eq!((d.state.copied_text.as_deref(), d.state.cursor), (Some("copied"), CursorIcon::Text));
    }

    #[test]
    fn images_go_once_scaled_to_the_largest_side_sent_and_are_freed() {
        let mut fonts = crate::text::test_fonts();
        let (mut enc, mut dec) = (FrameEncoder::new(), FrameDecoder::new());
        enc.max_image_side = 4;
        let big = Arc::new(ImageData { width: 8, height: 2, rgba: vec![9; 64] });
        let with = FrameOutput { images: Arc::new(BTreeMap::from([(LOADED_ID, big)])), ..frame(vec![quad(0.0)]) };
        let bytes = enc.encode(&with, &mut fonts, [10.0, 10.0], 1.0).unwrap();
        let image = dec.decode(&bytes).unwrap().output.images[&LOADED_ID].clone();
        assert_eq!((image.width, image.height, image.rgba.len()), (4, 1, 16));
        // Kept by both while it's loaded, and freed when it's gone
        let bytes = enc.encode(&FrameOutput { cursor: CursorIcon::Grab, ..with.clone() }, &mut fonts, [10.0, 10.0], 1.0).unwrap();
        assert!(bytes.len() < 200, "not sent again");
        assert!(dec.decode(&bytes).unwrap().output.images.contains_key(&LOADED_ID));
        // A damaged frame letting it go changes nothing: it's still there for the next whole one
        let mut other = FrameEncoder::new();
        other.max_image_side = 4;
        other.encode(&with, &mut fonts, [10.0, 10.0], 1.0).unwrap();
        let freeing = other.encode(&frame(vec![quad(0.0)]), &mut fonts, [10.0, 10.0], 1.0).unwrap();
        assert!(dec.decode(&freeing[..freeing.len() - 1]).is_err());
        assert!(dec.decode(&bytes).unwrap().output.images.contains_key(&LOADED_ID), "kept after the damaged frame");
        let bytes = enc.encode(&frame(vec![quad(0.0)]), &mut fonts, [10.0, 10.0], 1.0).unwrap();
        assert!(dec.decode(&bytes).unwrap().output.images.is_empty());
    }

    const LOADED_ID: u32 = crate::context::LOADED_IMAGE_IDS;

    #[test]
    fn damaged_bytes_are_an_error_not_a_panic() {
        let mut fonts = crate::text::test_fonts();
        let bytes = FrameEncoder::new().encode(&frame(vec![quad(0.0), quad(1.0)]), &mut fonts, [10.0, 10.0], 1.0).unwrap();
        for cut in [0, 3, 5, 20, bytes.len() - 1] {
            assert!(FrameDecoder::new().decode(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        // A frame keeping quads the decoder never had
        let mut keeps = bytes.clone();
        let at = 4 + 1 + 12 + 2 + 4;
        keeps[at..at + 4].copy_from_slice(&5u32.to_le_bytes());
        assert!(FrameDecoder::new().decode(&keeps).is_err());
    }

    /// Image data made by hand can have more or fewer bytes than its size needs (a renderer draws
    /// nothing for one with fewer): sent as its size says, or as no picture, so the frame is still
    /// read and the two sides stay in step.
    #[test]
    fn an_image_whose_bytes_arent_its_sizes_still_goes_in_a_frame_that_can_be_read() {
        let mut fonts = crate::text::test_fonts();
        for (bytes, shown) in [(20, (2, 2, 16)), (10, (0, 0, 0))] {
            let (mut enc, mut dec) = (FrameEncoder::new(), FrameDecoder::new());
            let odd = Arc::new(ImageData { width: 2, height: 2, rgba: vec![7; bytes] });
            let with = FrameOutput { images: Arc::new(BTreeMap::from([(LOADED_ID, odd)])), ..frame(vec![quad(0.0)]) };
            let sent = enc.encode(&with, &mut fonts, [10.0, 10.0], 1.0).unwrap();
            let d = dec.decode(&sent).expect("read");
            let image = &d.output.images[&LOADED_ID];
            assert_eq!((image.width, image.height, image.rgba.len()), shown, "{bytes} bytes for 2 by 2");
        }
    }

    /// A sender naming image after image with no pixels is refused too: each is kept, and their
    /// bytes alone would never reach the most a decoder holds.
    #[test]
    fn more_images_than_a_screen_shows_are_refused_even_with_no_pixels() {
        let mut fonts = crate::text::test_fonts();
        let mut dec = FrameDecoder::new();
        let mut sent = FrameEncoder::new().encode(&frame(vec![quad(0.0)]), &mut fonts, [10.0, 10.0], 1.0).unwrap();
        dec.decode(&sent).expect("the frame as it was sent");
        // The same frame again, adding one image too many, each with no size and no bytes
        let count = MOST_IMAGES as u32 + 1;
        let at = sent.len() - 4;
        sent[at..].copy_from_slice(&count.to_le_bytes());
        for id in 0..count {
            for v in [LOADED_ID + id, 0, 0, 0] {
                sent.extend_from_slice(&v.to_le_bytes());
            }
        }
        assert_eq!(dec.decode(&sent).err(), Some(FrameError("its images are more than a screen holds")));
    }

    #[test]
    fn every_key_sent_as_a_browser_names_it_comes_back_as_itself() {
        let mut keys: Vec<Key> = "abcdefghijklmnopqrstuvwxyz0123456789-=+,./\\;'`[] ".chars().filter_map(Key::from_char).collect();
        keys.extend((1..=24).filter_map(Key::function));
        keys.extend([Key::Left, Key::Right, Key::Up, Key::Down, Key::Home, Key::End, Key::PageUp, Key::PageDown, Key::Insert, Key::Backspace, Key::Delete, Key::Enter, Key::Escape, Key::Tab, Key::ContextMenu]);
        assert_eq!(keys.len(), 88, "every key the UI has");
        for key in keys {
            assert_eq!(web_key(to_web_key(key)), Some(key), "{key:?} as {:?}", to_web_key(key));
        }
        assert_eq!(to_web_key(Key::A), "a");
        assert_eq!(to_web_key(Key::Down), "ArrowDown");
    }

    #[test]
    fn a_browsers_keys_are_the_uis() {
        assert_eq!(web_key("ArrowDown"), Some(Key::Down));
        assert_eq!(web_key("a"), Some(Key::A));
        assert_eq!(web_key("Z"), Some(Key::Z));
        assert_eq!(web_key("7"), Some(Key::Num7));
        assert_eq!(web_key("F5"), Some(Key::F5));
        assert_eq!(web_key(" "), Some(Key::Space));
        assert_eq!(web_key("-"), Some(Key::Minus));
        assert_eq!((web_key("Shift"), web_key("é"), web_key("F99")), (None, None, None));
    }
}
