//! Decodes every fixture in `tests/fixtures` (written by `make.py` there) and compares it with
//! what Pillow, which uses libwebp, decoded it to.

use fabric_webp::{Animation, FRAME_RECORD_PIXELS, WebpError, decode, decode_frames, decode_frames_with_limit, decode_with_limit};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Width, height, frame count, loop count and each frame's delay, as Pillow read them.
fn info(name: &str) -> Vec<u32> {
    String::from_utf8(fixture(&format!("{name}.info"))).unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect()
}

/// The largest difference of any channel of any pixel.
fn max_diff(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(&x, &y)| x.abs_diff(y)).max().unwrap_or(0)
}

/// Decodes NAME.webp and checks it against Pillow's decode: alpha exactly, colour within
/// `tolerance` per channel. Returns the largest difference.
fn check(name: &str, tolerance: u8) -> u8 {
    let data = fixture(&format!("{name}.webp"));
    let expected = fixture(&format!("{name}.rgba"));
    let info = info(name);
    let anim: Animation = decode_frames(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!((anim.width, anim.height, anim.frames.len() as u32), (info[0], info[1], info[2]), "{name}");
    let frame_size = (info[0] * info[1] * 4) as usize;
    let mut worst = 0;
    for (i, frame) in anim.frames.iter().enumerate() {
        let want = &expected[i * frame_size..(i + 1) * frame_size];
        let diff = max_diff(&frame.rgba, want);
        assert!(diff <= tolerance, "{name} frame {i}: a channel differs by {diff}");
        let alpha = |p: &[u8]| p.chunks(4).map(|c| c[3]).collect::<Vec<_>>();
        assert_eq!(alpha(&frame.rgba), alpha(want), "{name} frame {i}: alpha");
        worst = worst.max(diff);
        if info[2] > 1 {
            assert_eq!(frame.delay_ms, info[4 + i], "{name} frame {i}: delay");
        }
    }
    if info[2] > 1 {
        assert_eq!(anim.loop_count as u32, info[3], "{name}: loop count");
    }
    // `decode` gives the first frame on its own
    assert_eq!(decode(&data).unwrap().rgba, anim.frames[0].rgba, "{name}");
    worst
}

const LOSSY: [&str; 18] = [
    "lossy_grey",
    "lossy_q5",
    "lossy_q50",
    "lossy_q95",
    "lossy_q100",
    "lossy_big",
    "lossy_simple",
    "lossy_parts",
    "lossy_noseg",
    "lossy_flat",
    "lossy_exif",
    "alpha",
    "alpha_filtered",
    "alpha_lossy",
    "alpha_raw",
    "alpha_horizontal",
    "alpha_vertical",
    "alpha_gradient",
];
const LOSSLESS: [&str; 6] = ["lossless", "lossless_2", "lossless_4", "lossless_12", "lossless_big", "lossless_fast"];
const ANIMATED_LOSSLESS: [&str; 1] = ["anim_lossless"];
const ANIMATED_LOSSY: [&str; 3] = ["anim_lossy", "anim_mixed", "anim_pillow"];

/// Lossy pictures are allowed to differ from libwebp's by this much per channel. VP8 itself is
/// decoded exactly (its arithmetic is fully specified); what decoders may differ in is turning
/// Y'CbCr into RGB, where libwebp's default upsampling and fixed-point formulas are followed here.
/// Every fixture matches exactly (a difference of 0); the 2 allows only for rounding changes in a
/// later libwebp, never for a different picture.
const LOSSY_TOLERANCE: u8 = 2;

#[test]
fn lossless_pictures_match_libwebp_exactly() {
    for name in LOSSLESS {
        assert_eq!(check(name, 0), 0, "{name}");
    }
}

#[test]
fn lossy_pictures_match_libwebp() {
    for name in LOSSY {
        check(name, LOSSY_TOLERANCE);
    }
}

#[test]
fn animations_match_libwebp_frame_by_frame() {
    for name in ANIMATED_LOSSLESS {
        assert_eq!(check(name, 0), 0, "{name}");
    }
    for name in ANIMATED_LOSSY {
        check(name, LOSSY_TOLERANCE);
    }
}

#[test]
fn a_frame_is_drawn_at_its_pictures_size_whatever_its_anmf_chunk_says() {
    // anim_lossless with its second frame's ANMF chunk saying 12 and 23562 wide, where its picture is 10: libwebp
    // (Pillow 12 with libwebp 1.6.0) takes the picture's size and shows the animation as it was
    let file = fixture("anim_lossless.webp");
    let expected = fixture("anim_lossless.rgba");
    assert_eq!(&file[1010..1014], b"ANMF");
    for width in [12u32, 23562] {
        let mut changed = file.clone();
        changed[1024..1027].copy_from_slice(&(width - 1).to_le_bytes()[..3]);
        let anim = decode_frames(&changed).unwrap_or_else(|e| panic!("{width}: {e}"));
        assert_eq!(anim.frames.len(), 5, "{width}");
        assert!(anim.frames.iter().flat_map(|f| &f.rgba).eq(&expected), "{width}");
    }
}

#[test]
fn a_picture_whose_data_runs_into_its_chunks_pad_decodes_as_libwebp_decodes_it() {
    // lossless.webp with a byte of its data changed, so that its coded pixels run a few bits past the VP8L chunk
    // into its pad byte: libwebp's demuxer gives the decoder the pad too, and Pillow shows the picture
    assert_eq!(check("lossless_pad", 0), 0);
}

#[test]
fn the_chunk_after_a_frame_is_read_where_its_picture_ends() {
    // anim_pillow with its third frame's ANMF chunk saying 650 bytes, where its chunks take 572, so that it ends in
    // the middle of the fourth frame: libwebp reads on from the end of the third frame's picture, and Pillow shows
    // the animation as it was
    let file = fixture("anim_pillow.webp");
    let expected = fixture("anim_pillow.rgba");
    assert_eq!(&file[1608..1616], b"ANMF\x3c\x02\0\0");
    let mut changed = file.clone();
    changed[1612..1614].copy_from_slice(&650u16.to_le_bytes());
    let anim = decode_frames(&changed).unwrap();
    assert_eq!(anim.frames.len(), 4);
    assert!(anim.frames.iter().flat_map(|f| &f.rgba).eq(&expected));
    // One that says less than its chunks take is refused, as libwebp refuses it
    changed[1612..1614].copy_from_slice(&570u16.to_le_bytes());
    assert!(decode_frames(&changed).is_err());
}

#[test]
fn an_animation_ends_at_a_frame_whose_picture_cant_be_decoded() {
    // anim_lossless and anim_lossy with their third frame's coded picture (after its header) made 0xFF bytes:
    // libwebp's animation decoder, and so Pillow and browsers, shows the two frames before it, as they were
    for (name, damaged) in [("anim_lossless", 1415..1746), ("anim_lossy", 804..890)] {
        let mut file = fixture(&format!("{name}.webp"));
        let expected = fixture(&format!("{name}.rgba"));
        let frame_size = expected.len() / info(name)[2] as usize;
        file[damaged.clone()].fill(0xFF);
        let anim = decode_frames(&file).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(anim.frames.len(), 2, "{name}");
        assert!(anim.frames.iter().flat_map(|f| &f.rgba).eq(&expected[..2 * frame_size]), "{name}");
        // The first frame alone is the picture
        assert_eq!(decode(&file).map(|i| i.rgba), Ok(expected[..frame_size].to_vec()), "{name}");
    }
    // A first frame that can't be decoded is still an error, as there's nothing to show
    let mut file = fixture("anim_lossless.webp");
    file[44 + 8 + 16 + 8 + 5..44 + 8 + 958].fill(0xFF);
    assert!(decode_frames(&file).is_err());
    assert!(decode(&file).is_err());
}

#[test]
fn an_anmf_chunk_without_a_picture_is_no_frame() {
    // anim_lossless (5 frames) with a frame's picture chunk renamed, or an ANMF chunk of nothing but its header put
    // before the second frame: libwebp's demuxer leaves that frame out and reads on, and Pillow shows the others
    let file = fixture("anim_lossless.webp");
    let expected = fixture("anim_lossless.rgba");
    let frame_size = expected.len() / 5;
    let frames = |data: &[u8]| decode_frames(data).map(|a| a.frames.into_iter().map(|f| f.rgba).collect::<Vec<_>>());
    let mut renamed = file.clone();
    assert_eq!(&renamed[1034..1038], b"VP8L");
    renamed[1034..1038].copy_from_slice(b"XXXX");
    let shown = frames(&renamed).unwrap();
    assert_eq!(shown.len(), 4);
    assert_eq!(shown[0], expected[..frame_size]);
    let mut empty = file[..1010].to_vec();
    empty.extend_from_slice(b"ANMF\x10\0\0\0");
    empty.extend_from_slice(&[0; 16]);
    empty.extend_from_slice(&file[1010..]);
    let size = (empty.len() - 8) as u32;
    empty[4..8].copy_from_slice(&size.to_le_bytes());
    let shown = frames(&empty).unwrap();
    assert_eq!(shown.concat(), expected);
}

fn all() -> impl Iterator<Item = &'static str> {
    LOSSY.into_iter().chain(LOSSLESS).chain(ANIMATED_LOSSLESS).chain(ANIMATED_LOSSY)
}

#[test]
fn limits_are_kept() {
    let data = fixture("lossless_big.webp");
    // 128 × 96 = 12,288 pixels
    assert_eq!(decode_with_limit(&data, 12_287), Err(WebpError::TooLarge));
    assert!(decode_with_limit(&data, 12_288).is_ok());
    let lossy = fixture("lossy_big.webp");
    assert_eq!(decode_with_limit(&lossy, 100), Err(WebpError::TooLarge));
    // An animation of 6 frames of 24 × 18 = 432 pixels each, and their records
    let anim = fixture("anim_lossy.webp");
    let six = (432 + FRAME_RECORD_PIXELS) * 6;
    assert_eq!(decode_frames_with_limit(&anim, 431, u64::MAX), Err(WebpError::TooLarge));
    assert_eq!(decode_frames_with_limit(&anim, 432, six - 1), Err(WebpError::TooLarge));
    assert_eq!(decode_frames_with_limit(&anim, 432, six).map(|a| a.frames.len()), Ok(6));
    // Only the first frame counts when only it is decoded
    assert!(decode_with_limit(&anim, 432).is_ok());
    // A still picture is one frame, within the frames' budget as well as the canvas limit
    assert_eq!(decode_frames_with_limit(&data, u64::MAX, 0), Err(WebpError::TooLarge));
    assert_eq!(decode_frames_with_limit(&data, u64::MAX, 12_287), Err(WebpError::TooLarge));
    assert_eq!(decode_frames_with_limit(&lossy, u64::MAX, 100), Err(WebpError::TooLarge));
    assert_eq!(decode_frames_with_limit(&data, 12_288, 12_288).map(|a| a.frames.len()), Ok(1));
}

#[test]
fn other_formats_are_not_webp() {
    for data in [&b""[..], b"GIF89a\x01\x00\x01\x00", b"\x89PNG\r\n\x1a\n\0\0\0\0", b"RIFF\x04\0\0\0WAVE"] {
        assert_eq!(decode(data), Err(WebpError::NotWebp), "{data:?}");
    }
}

#[test]
fn cut_short_files_are_refused_without_panicking() {
    for name in all() {
        let data = fixture(&format!("{name}.webp"));
        let step = (data.len() / 300).max(1);
        for len in (0..data.len()).step_by(step) {
            let result = decode_frames(&data[..len]);
            // Cut inside the picture data, it can't decode; metadata after it may be cut off
            if len < data.len() * 3 / 4 {
                assert!(result.is_err(), "{name} cut to {len} bytes decoded");
            }
        }
    }
}

/// A small, deterministic random number generator (xorshift).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn garbage_is_refused_without_panicking() {
    let mut rng = Rng(0x5eed);
    for len in [0, 1, 12, 20, 30, 100, 1000] {
        for _ in 0..50 {
            let noise: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            assert!(decode(&noise).is_err());
            // Noise in a well-formed container, as each kind of picture
            for kind in [&b"VP8 "[..], b"VP8L", b"ALPH"] {
                let mut file = b"RIFF".to_vec();
                file.extend_from_slice(&(len as u32 + 12).to_le_bytes());
                file.extend_from_slice(b"WEBP");
                file.extend_from_slice(kind);
                file.extend_from_slice(&(len as u32).to_le_bytes());
                file.extend_from_slice(&noise);
                let _ = decode_frames_with_limit(&file, 1 << 20, 1 << 22);
            }
        }
    }
}

#[test]
fn mutated_fixtures_decode_or_fail_without_panicking() {
    let mut rng = Rng(0x1234_5678_9abc_def0);
    for name in all() {
        let data = fixture(&format!("{name}.webp"));
        for _ in 0..150 {
            let mut bad = data.clone();
            for _ in 0..1 + rng.next() % 4 {
                let at = (rng.next() % bad.len() as u64) as usize;
                bad[at] = match rng.next() % 3 {
                    0 => rng.next() as u8,
                    1 => bad[at] ^ (1 << (rng.next() % 8)),
                    _ => 0xff,
                };
            }
            // A small limit, so a mutated size can't make the test slow
            let _ = decode_frames_with_limit(&bad, 1 << 18, 1 << 20);
        }
    }
}
