//! Checks what decoding holds at once against the budget it's charged to: an allocator of its own
//! counts what each test's thread holds, and pictures large enough for their pixels to show are
//! made here, a lossy one from a frame of zeros (every flag off, every block flat) and lossless
//! ones of one colour, whose codes take no bits a pixel.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use fabric_webp::{MAX_ANIMATION_PIXELS, MAX_PIXELS, WebpError, decode_frames_with_limits, decode_with_limits};

struct Counting;

thread_local! {
    /// Bytes this thread holds, and the most it has held since `peak_of` began.
    static HELD: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

fn hold(more: usize, less: usize) {
    let _ = HELD.try_with(|held| {
        let (now, peak) = held.get();
        let now = (now + more).saturating_sub(less);
        held.set((now, peak.max(now)));
    });
}

// SAFETY: every call is passed on to the system allocator unchanged; only sizes are counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        hold(layout.size(), 0);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        hold(0, layout.size());
        unsafe { System.dealloc(p, layout) }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // Both are held while the bytes move
        hold(size, 0);
        hold(0, layout.size());
        unsafe { System.realloc(p, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The most bytes held at once while `f` runs, beyond what was held before it.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = HELD.with(|held| {
        let (now, _) = held.get();
        held.set((now, now));
        now
    });
    let value = f();
    (value, HELD.with(|held| held.get().1) - before)
}

/// What decoding holds beyond its pictures: codes, readers and lists, a few kilobytes.
const SLACK: usize = 64 * 1024;

const SIDE: u16 = 1024;
const PIXELS: usize = SIDE as usize * SIDE as usize;

/// Writes bits lowest first, as VP8L reads them.
struct Writer {
    out: Vec<u8>,
    bit: u32,
}

impl Writer {
    fn put(&mut self, v: u32, n: u32) {
        for i in 0..n {
            if self.bit == 0 {
                self.out.push(0);
            }
            *self.out.last_mut().unwrap() |= ((v >> i & 1) as u8) << self.bit;
            self.bit = (self.bit + 1) % 8;
        }
    }

    /// A simple code of one 8-bit symbol, which takes no bits a pixel.
    fn one_symbol(&mut self, s: u32) {
        self.put(1, 1);
        self.put(0, 1);
        self.put(1, 1);
        self.put(s, 8);
    }
}

/// A lossless image stream whose every pixel has green `green`, alpha 255 and no red or blue;
/// with `indexed`, through colour indexing of 256 colours, the colour of index `green`, whose green
/// is 16 × (`green` + 1).
fn lossless_stream(w: &mut Writer, indexed: bool, green: u32) {
    if indexed {
        w.put(1, 1);
        w.put(3, 2);
        w.put(255, 8);
        // The table: no cache, each colour 16 more green than the one before
        w.put(0, 1);
        for s in [0x10, 0, 0, 0, 0] {
            w.one_symbol(s);
        }
    }
    w.put(0, 1); // no more transforms
    w.put(0, 1); // no cache
    w.put(0, 1); // no meta codes
    for s in [green, 0, 0, 0xff, 0] {
        w.one_symbol(s);
    }
}

/// A VP8L picture of `SIDE` × `SIDE`, every pixel green 0x40, or with `indexed`, the colour of
/// index 5 of 256: green 0x60 and no alpha.
fn vp8l(indexed: bool) -> Vec<u8> {
    let mut w = Writer { out: vec![0x2f], bit: 0 };
    w.put(SIDE as u32 - 1, 14);
    w.put(SIDE as u32 - 1, 14);
    w.put(0, 1);
    w.put(0, 3);
    lossless_stream(&mut w, indexed, if indexed { 5 } else { 0x40 });
    w.out
}

/// An ALPH chunk's payload of alpha `0x60`, compressed without transforms or with colour indexing.
fn alph(indexed: bool) -> Vec<u8> {
    let mut w = Writer { out: vec![1], bit: 0 };
    lossless_stream(&mut w, indexed, if indexed { 5 } else { 0x60 });
    w.out
}

/// A VP8 key frame of `SIDE` × `SIDE` whose partitions are zeros: every flag is off and every
/// block flat, so it decodes to one grey.
fn vp8() -> Vec<u8> {
    let first = 1 << 16;
    let tag = first << 5 | 1 << 4;
    let mut out = vec![tag as u8, (tag >> 8) as u8, (tag >> 16) as u8, 0x9d, 0x01, 0x2a];
    out.extend(SIDE.to_le_bytes());
    out.extend(SIDE.to_le_bytes());
    out.resize(out.len() + first + (1 << 18), 0);
    out
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

fn riff(chunks: &[u8]) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(chunks.len() as u32 + 4).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(chunks);
    out
}

/// The extended format's header, for a canvas of `SIDE` × `SIDE` with `flags`.
fn vp8x(flags: u8) -> Vec<u8> {
    let side = (SIDE as u32 - 1).to_le_bytes();
    vec![flags, 0, 0, 0, side[0], side[1], side[2], side[0], side[1], side[2]]
}

/// A lossy picture with alpha: the ALPH and VP8 chunks.
fn lossy_with_alpha(indexed: bool) -> Vec<u8> {
    let mut out = Vec::new();
    chunk(&mut out, b"ALPH", &alph(indexed));
    chunk(&mut out, b"VP8 ", &vp8());
    out
}

/// An animation of two whole-canvas frames, each a lossy picture with alpha, not blended.
fn animation() -> Vec<u8> {
    let mut chunks = Vec::new();
    chunk(&mut chunks, b"VP8X", &vp8x(0x12));
    chunk(&mut chunks, b"ANIM", &[0, 0, 0, 0, 0, 0]);
    let side = (SIDE as u32 - 1).to_le_bytes();
    for _ in 0..2 {
        // Not blended, so each replaces the last
        let mut anmf = vec![0, 0, 0, 0, 0, 0, side[0], side[1], side[2], side[0], side[1], side[2], 100, 0, 0, 2];
        anmf.extend(lossy_with_alpha(true));
        chunk(&mut chunks, b"ANMF", &anmf);
    }
    riff(&chunks)
}

/// Every pixel of `rgba` is `pixel`.
fn all(rgba: &[u8], pixel: [u8; 4]) -> bool {
    rgba.len() == PIXELS * 4 && rgba.chunks(4).all(|p| p == pixel)
}

/// Every pixel of `rgba` is grey, of alpha `alpha` (the flat blocks' grey is a level or two
/// lighter along the edges, which are predicted from outside the picture).
fn grey(rgba: &[u8], alpha: u8) -> bool {
    rgba.len() == PIXELS * 4 && rgba.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2] && (128..=133).contains(&p[0]) && p[3] == alpha)
}

#[test]
fn a_lossy_picture_with_alpha_holds_its_planes_and_rgba_and_no_more() {
    // The alpha is decoded first, and its pixels let go, so what's held at once is the alpha's
    // byte a pixel, the planes' one and a half and the RGBA's four; colour indexing's alpha is
    // unpacked straight to its bytes, never to pixels of four
    for indexed in [false, true] {
        let mut chunks = Vec::new();
        chunk(&mut chunks, b"VP8X", &vp8x(0x10));
        chunks.extend(lossy_with_alpha(indexed));
        let data = riff(&chunks);
        let (image, peak) = peak_of(|| decode_with_limits(&data, MAX_PIXELS, u64::MAX).unwrap());
        assert!(grey(&image.rgba, 0x60), "indexed: {indexed}");
        assert!(peak <= 7 * PIXELS, "indexed: {indexed}: {peak} bytes held at once, {} a pixel", peak as f64 / PIXELS as f64);
        // A budget it fits in, and one it doesn't, which refuses it without going over
        assert!(decode_with_limits(&data, MAX_PIXELS, 7 * PIXELS as u64).is_ok());
        let (refused, peak) = peak_of(|| decode_with_limits(&data, MAX_PIXELS, 6 * PIXELS as u64));
        assert_eq!(refused, Err(WebpError::TooLarge));
        assert!(peak <= 6 * PIXELS, "{peak} bytes held at once, for a budget of {}", 6 * PIXELS);
    }
}

#[test]
fn a_lossless_picture_is_its_own_rgba() {
    // The coded pixels are kept as RGBA, so they're returned as they are, without a copy beside
    // them; colour indexing of more than 16 colours stores an index a pixel, which is looked up in
    // place
    for (indexed, pixel) in [(false, [0, 0x40, 0, 0xff]), (true, [0, 0x60, 0, 0])] {
        let mut chunks = Vec::new();
        chunk(&mut chunks, b"VP8L", &vp8l(indexed));
        let data = riff(&chunks);
        let (image, peak) = peak_of(|| decode_with_limits(&data, MAX_PIXELS, u64::MAX).unwrap());
        assert!(all(&image.rgba, pixel), "indexed: {indexed}");
        assert!(peak <= 4 * PIXELS + SLACK, "indexed: {indexed}: {peak} bytes held at once, {} a pixel", peak as f64 / PIXELS as f64);
    }
}

#[test]
fn an_animation_holds_no_more_than_its_budget() {
    // Two frames: while the second is decoded, the canvas is held; then the first frame kept, the
    // canvas and the second frame's RGBA, twelve bytes a pixel
    let data = animation();
    let (animation, peak) = peak_of(|| decode_frames_with_limits(&data, MAX_PIXELS, MAX_ANIMATION_PIXELS, u64::MAX).unwrap());
    assert_eq!(animation.frames.len(), 2);
    assert!(grey(&animation.frames[1].rgba, 0x60));
    assert!(peak <= 12 * PIXELS + SLACK, "{peak} bytes held at once, {} a pixel", peak as f64 / PIXELS as f64);
    // Under any budget, it's decoded or refused without going over it
    for budget in [3, 6, 9, 11, 12, 13].map(|b| b * PIXELS + SLACK) {
        let (result, peak) = peak_of(|| decode_frames_with_limits(&data, MAX_PIXELS, MAX_ANIMATION_PIXELS, budget as u64).map(|a| a.frames.len()));
        assert!(result == Ok(2) || result == Err(WebpError::TooLarge), "{result:?}");
        assert!(peak <= budget, "{peak} bytes held at once, for a budget of {budget}");
    }
}
