//! Checks that what decoding allocates follows the pixels a GIF shows, not how much data it
//! holds: a small picture with megabytes of compressed data or extension blocks costs no more
//! than one without. An allocator of its own counts what each test's thread has allocated.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use fabric_gif::{FRAME_RECORD_PIXELS, decode, decode_frames};

struct Counting;

thread_local! {
    /// Bytes this thread has allocated and not freed since `peak_while` began, and the most at once.
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    /// Bytes this thread has allocated in all, freed or not.
    static TOTAL: Cell<isize> = const { Cell::new(0) };
}

fn count(bytes: isize) {
    let _ = TOTAL.try_with(|total| total.set(total.get() + bytes.max(0)));
    let _ = LIVE.try_with(|live| {
        let now = live.get() + bytes;
        live.set(now);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(now)));
    });
}

// SAFETY: every call is passed on to the system allocator unchanged; only sizes are counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            count(layout.size() as isize);
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        count(-(layout.size() as isize));
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, size) };
        if !q.is_null() {
            count(size as isize - layout.size() as isize);
        }
        q
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The most bytes `f` had allocated at once on this thread.
fn peak_while(f: impl FnOnce()) -> isize {
    LIVE.with(|l| l.set(0));
    PEAK.with(|p| p.set(0));
    f();
    PEAK.with(|p| p.get())
}

/// A 1 × 1 GIF with a red and a black colour, then `body`, then the trailer.
fn gif(body: &[u8]) -> Vec<u8> {
    let mut out = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\x00\x00\x00\x00\x00".to_vec();
    out.extend_from_slice(body);
    out.push(0x3b);
    out
}

/// An image descriptor at `x`, 1 × 1, whose LZW data is followed by
/// `extra` sub-blocks of 255 bytes.
fn frame(x: u16, extra: usize) -> Vec<u8> {
    let mut out = vec![0x2c];
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&[0, 0, 1, 0, 1, 0, 0, 2]);
    // 2-bit indexes, so codes of 3 bits: clear (4), 0, end (5)
    out.extend_from_slice(&[2, 0b0100_0100, 0b0000_0001]);
    for _ in 0..extra {
        out.push(255);
        out.extend(std::iter::repeat_n(0x55, 255));
    }
    out.push(0);
    out
}

/// A graphic control extension (delay 30) followed by `extra` sub-blocks of 255 bytes.
fn control(extra: usize) -> Vec<u8> {
    let mut out = vec![0x21, 0xf9, 4, 0, 30, 0, 0];
    for _ in 0..extra {
        out.push(255);
        out.extend(std::iter::repeat_n(0x55, 255));
    }
    out.push(0);
    out
}

/// What decoding `body` allocates at most, with the result.
fn cost(body: &[u8]) -> (isize, fabric_gif::Animation) {
    let data = gif(body);
    let mut result = None;
    let peak = peak_while(|| result = Some(decode_frames(&data).unwrap()));
    (peak, result.unwrap())
}

/// About 2 MB of sub-blocks.
const MANY: usize = 8_000;

#[test]
fn data_a_frame_does_not_need_costs_no_memory() {
    let (small, shown) = cost(&frame(0, 0));
    assert_eq!(shown.frames[0].rgba, [255, 0, 0, 255]);
    // The same frame with megabytes more data than its one pixel needs
    let (large, shown) = cost(&frame(0, MANY));
    assert_eq!(shown.frames[0].rgba, [255, 0, 0, 255]);
    assert!(large < small + 4096, "{large} bytes, against {small}");
    // A frame off the canvas, with megabytes of data, before the one that shows
    let (off, shown) = cost(&[frame(5, MANY), frame(0, 0)].concat());
    assert_eq!(shown.frames.len(), 2);
    assert!(off < small + 4096, "{off} bytes, against {small}");
}

#[test]
fn a_graphic_control_with_more_blocks_costs_no_memory() {
    let (small, shown) = cost(&[control(0), frame(0, 0)].concat());
    assert_eq!(shown.frames[0].delay_ms, 300);
    let (large, shown) = cost(&[control(MANY), frame(0, 0)].concat());
    assert_eq!(shown.frames[0].delay_ms, 300);
    assert!(large < small + 4096, "{large} bytes, against {small}");
}

#[test]
fn frames_using_the_global_colour_table_do_not_copy_it() {
    // A 256-colour global table and 1,000 frames of one pixel each: what each frame allocates is its pixel, its
    // place on the list and its copy of the 1 × 1 canvas, not a copy of the 1 KiB table
    let mut data = b"GIF89a\x01\x00\x01\x00\x87\x00\x00".to_vec();
    data.extend((0..=255u8).flat_map(|i| [i, 0, 0]));
    for _ in 0..1000 {
        data.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 8, 4]);
        // 9-bit codes: clear (256), index 9, end (257)
        data.extend([0x00, 0x13, 0x04, 0x04, 0]);
    }
    data.push(0x3b);
    TOTAL.with(|t| t.set(0));
    let animation = decode_frames(&data).unwrap();
    let total = TOTAL.with(|t| t.get());
    assert_eq!(animation.frames.len(), 1000);
    assert_eq!(animation.frames[999].rgba, [9, 0, 0, 255]);
    assert!(total < 1000 * 256, "{total} bytes allocated for 1,000 frames");
}

/// A GIF of a `cw × ch` canvas holding one frame of `fw × fh` at its corner, whose LZW data (2-bit
/// indexes) makes every entry of the table, each the one before and its first index again, then
/// repeats the longest, of 4,091 indexes, until it has made `target` indexes: about 4,090
/// indexes a code, the most LZW makes. A frame larger than the canvas comes after a first frame
/// of one red pixel, as the canvas takes in the first frame.
fn lzw_bomb(cw: u16, ch: u16, fw: u16, fh: u16, target: usize) -> Vec<u8> {
    let mut codes = vec![(4u16, 3u32), (0, 3)];
    let (mut width, mut next, mut length, mut made) = (3u32, 6u16, 1usize, 1usize);
    while next < 4096 && made < target {
        codes.push((next, width));
        length += 1;
        made += length;
        next += 1;
        if next >= 1 << width && width < 12 {
            width += 1;
        }
    }
    while made < target {
        codes.push((4095, 12));
        made += length;
    }
    codes.push((5, 12));
    let (mut bytes, mut bits, mut count) = (Vec::new(), 0u32, 0u32);
    for (code, width) in codes {
        bits |= (code as u32) << count;
        count += width;
        while count >= 8 {
            bytes.push(bits as u8);
            bits >>= 8;
            count -= 8;
        }
    }
    if count > 0 {
        bytes.push(bits as u8);
    }
    let mut out = b"GIF89a".to_vec();
    out.extend([cw.to_le_bytes(), ch.to_le_bytes()].concat());
    out.extend([0x81, 0, 0, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
    if fw > cw || fh > ch {
        // Codes clear, 1 and end, of 3 bits
        out.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x4c, 0x01, 0]);
    }
    out.push(0x2c);
    out.extend([0u16, 0, fw, fh].iter().flat_map(|v| v.to_le_bytes()));
    out.extend([0, 2]);
    for block in bytes.chunks(255) {
        out.push(block.len() as u8);
        out.extend_from_slice(block);
    }
    out.extend([0, 0x3b]);
    out
}

#[test]
fn lzw_holds_no_more_indexes_than_it_was_charged_for() {
    // The indexes a frame needs are charged before they're decoded: its rows that reach the canvas, the last
    // of them as far as the canvas goes. What decoding holds at once is those, the canvas, and a little more
    // (the code table of 4,096 entries and the list of rows)
    for (cw, ch, fw, fh) in [(1u16, 64u16, 65535u16, 64u16), (512, 512, 512, 512), (300, 200, 300, 200)] {
        let needed = (ch as usize - 1) * fw as usize + cw as usize;
        let canvas = cw as usize * ch as usize;
        // A frame each, and the first frame of one pixel when the frame is larger than the canvas
        let frames = if fw > cw || fh > ch { 2 } else { 1 };
        let budget = (needed + 1 + frames * (canvas + FRAME_RECORD_PIXELS as usize) * 4) as isize;
        let data = lzw_bomb(cw, ch, fw, fh, needed + 8000);
        let mut shown = None;
        let peak = peak_while(|| shown = Some(decode_frames(&data).unwrap()));
        let shown = shown.unwrap();
        assert_eq!((shown.width, shown.height, shown.frames.len()), (cw as u32, ch as u32, frames));
        assert_eq!(shown.frames.last().unwrap().rgba[..4], [0, 0, 0, 255]);
        assert!(peak <= budget + 65536, "{cw} × {ch}, frame {fw} × {fh}: {peak} bytes held at once, for {budget}");
        let mut first = None;
        let peak = peak_while(|| first = Some(decode(&data).unwrap()));
        assert_eq!(first.unwrap().rgba.len(), canvas * 4);
        assert!(peak <= budget + 65536, "{cw} × {ch}, frame {fw} × {fh}: {peak} bytes held at once, for {budget}");
    }
}
