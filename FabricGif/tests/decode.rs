//! Decodes the fixtures `tests/fixtures/make.py` wrote and compares them with Pillow's decode,
//! then checks that damaged and random data never panics.
//!
//! GIF is lossless, so the pixels must match exactly. The one exception is a transparent
//! pixel's colour, which means nothing: Pillow keeps the colour of the transparent index, and
//! this crate leaves the colour underneath (black, on a clear canvas), so only alpha is
//! compared where it's 0.

use fabric_gif::{FRAME_RECORD_PIXELS, GifError, decode, decode_frames, decode_frames_with_limit, decode_with_limit};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Every fixture's name.
fn names() -> Vec<String> {
    let dir = format!("{}/tests/fixtures", env!("CARGO_MANIFEST_DIR"));
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.unwrap().file_name().to_str()?.strip_suffix(".gif").map(String::from)).collect();
    names.sort();
    assert!(names.len() >= 12, "fixtures missing: {names:?}");
    names
}

/// What `name.info` says: width, height, frame count, loop count (-1 for none), then each
/// frame's delay in milliseconds.
fn info(name: &str) -> Vec<i64> {
    String::from_utf8(fixture(&format!("{name}.info"))).unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect()
}

/// Checks decoded pixels against Pillow's, naming the first that differs.
fn same(name: &str, frame: usize, got: &[u8], want: &[u8]) {
    assert_eq!(got.len(), want.len(), "{name} frame {frame}: size");
    for (i, (g, w)) in got.chunks(4).zip(want.chunks(4)).enumerate() {
        let matches = if w[3] == 0 { g[3] == 0 } else { g == w };
        assert!(matches, "{name} frame {frame}, pixel {i}: {g:?}, Pillow {w:?}");
    }
}

#[test]
fn every_fixture_matches_pillow_frame_by_frame() {
    for name in names() {
        let info = info(&name);
        let data = fixture(&format!("{name}.gif"));
        let animation = decode_frames(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((animation.width as i64, animation.height as i64), (info[0], info[1]), "{name}");
        assert_eq!(animation.frames.len() as i64, info[2], "{name}: frames");
        assert_eq!(animation.loop_count.map_or(-1, |n| n as i64), info[3], "{name}: loop count");
        let want = fixture(&format!("{name}.rgba"));
        let size = (info[0] * info[1] * 4) as usize;
        for (i, frame) in animation.frames.iter().enumerate() {
            assert_eq!(frame.delay_ms as i64, info[4 + i], "{name} frame {i}: delay");
            same(&name, i, &frame.rgba, &want[i * size..(i + 1) * size]);
        }
        // The first frame alone is the same
        let first = decode(&data).unwrap();
        assert_eq!(first.rgba, animation.frames[0].rgba, "{name}");
    }
}

#[test]
fn the_fixtures_use_what_they_were_made_for() {
    // Each disposal method changes what the last frame shows
    let last = |name: &str| decode_frames(&fixture(&format!("{name}.gif"))).unwrap().frames.pop().unwrap().rgba;
    let (none, background, previous) = (last("anim_none"), last("anim_background"), last("anim_previous"));
    assert_ne!(none, background);
    assert_ne!(none, previous);
    assert_ne!(background, previous);
    // Interlaced and not, the same picture
    assert_eq!(decode(&fixture("interlaced.gif")).unwrap(), decode(&fixture("still.gif")).unwrap());
    // With and without a clear code once the table is full, the same picture
    assert_eq!(decode(&fixture("noise.gif")).unwrap(), decode(&fixture("noclear.gif")).unwrap());
}

#[test]
fn limits_are_kept() {
    let data = fixture("anim_none.gif");
    assert_eq!(decode_with_limit(&data, 37 * 23 - 1), Err(GifError::TooLarge));
    assert!(decode_with_limit(&data, 37 * 23).is_ok());
    // Four frames of the canvas, and their records
    let four = (37 * 23 + FRAME_RECORD_PIXELS) * 4;
    assert_eq!(decode_frames_with_limit(&data, 37 * 23, four - 1), Err(GifError::TooLarge));
    assert_eq!(decode_frames_with_limit(&data, 37 * 23, four).unwrap().frames.len(), 4);
    assert_eq!(decode(b"BM\x00\x00"), Err(GifError::NotGif));
}

/// A small, fixed random number generator (xorshift), so the tests are the same every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn cut_off_files_never_panic() {
    for name in names() {
        let data = fixture(&format!("{name}.gif"));
        for len in 0..data.len() {
            let _ = decode_frames(&data[..len]);
        }
    }
}

#[test]
fn random_data_never_panics() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for len in [0, 1, 6, 13, 100, 1000, 10000] {
        for _ in 0..20 {
            let mut data: Vec<u8> = (0..len).map(|_| random.next() as u8).collect();
            let _ = decode_frames(&data);
            // With a real header, so the blocks after it are read
            if len >= 13 {
                data[..6].copy_from_slice(b"GIF89a");
                let _ = decode_frames(&data);
            }
        }
    }
}

#[test]
fn changed_bytes_never_panic() {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for name in names() {
        let data = fixture(&format!("{name}.gif"));
        for _ in 0..300 {
            let mut changed = data.clone();
            for _ in 0..1 + random.next() % 8 {
                let at = (random.next() % changed.len() as u64) as usize;
                changed[at] = match random.next() % 3 {
                    0 => random.next() as u8,
                    1 => changed[at] ^ (1 << (random.next() % 8)),
                    _ => [0, 0xff, 0x21, 0x2c, 0x3b][(random.next() % 5) as usize],
                };
            }
            // Small limits keep a changed size from making each try slow
            let _ = decode_frames_with_limit(&changed, 1 << 20, 1 << 22);
        }
    }
}
