//! # Fabric JPEG
//!
//! Decodes JPEG images to RGBA, with no dependencies, for Fabric UI's file previews. Pictures come out as
//! libjpeg-turbo gives them by default (its accurate integer IDCT, "fancy" upsampling and colour conversion), so
//! they match what most other software shows, give or take a level here and there.
//!
//! It reads:
//!
//! - Baseline, extended (8-bit) and progressive JPEGs with Huffman coding, including progressive scans that refine
//!   coefficients a bit at a time (successive approximation). A Huffman table 0 or 1 that no DHT segment gave is the
//!   standard one, as libjpeg takes it, so Motion-JPEG frames and camera pictures that leave them out decode.
//! - Grayscale, YCbCr, RGB, and four-component CMYK and YCCK (as Adobe's APP14 segment says), with CMYK stored the
//!   way Adobe stores it (inverted) and turned to RGB as Pillow does.
//! - Any sampling factors from 1 to 4: 4:4:4, 4:2:2, 4:2:0, 4:1:1, 4:4:0 and odd ones such as 3 × 2.
//! - Restart intervals, finding its place again at the restart markers when data between them is damaged, or a marker
//!   is lost, as libjpeg-turbo does.
//! - Damaged data as libjpeg-turbo takes it, showing what it shows: a code no table has is read as symbol 0, a run
//!   past a block's end still places its coefficient, and the block the data ran out in is finished with zero bits.
//! - The EXIF orientation (of the first EXIF segment, as Pillow and browsers take it), given as
//!   [`Image::orientation`] for the caller to apply; the pixels aren't turned.
//!
//! It refuses arithmetic coding, 12-bit samples, and lossless and hierarchical JPEGs with
//! [`JpegError::Unsupported`], and two-component images, which libjpeg doesn't read either. It skips colour
//! profiles. A file cut short decodes as far as it goes, the rest grey, as browsers show it; a progressive one whose
//! first AC coefficients aren't all known exactly is smoothed from its blocks' DC values, as libjpeg-turbo does.
//!
//! Files are untrusted: images over [`MAX_PIXELS`] (or the limit given to [`decode_with_limit`]), or that would
//! need more than [`MAX_MEMORY`] bytes to decode (counting the whole MCUs that are allocated, not only the
//! picture's pixels), are refused before anything their size is allocated; scans that together would go through the
//! picture's coefficients more than 32 times aren't read from the one that would, the picture being made from those
//! before it; and corrupt data gives an error or a damaged picture, never a panic or a loop without end.
//!
//! The rule every Fabric image decoder keeps (JPEG, PNG, GIF and WebP): the work decoding does is at most a constant
//! times the bytes of input and the pixels of output, and the memory it holds at once is at most a budget worked out
//! before anything is allocated. Here the budget is [`MAX_MEMORY`] (or `max_bytes`), checked against what the frame
//! header says the picture needs. For the work, a block a scan reads costs the bits it's coded in, and a block within
//! an end-of-band run whose band holds no coefficient yet is passed over without going through its coefficients, as
//! the run says nothing about it: so a run of thousands of blocks in a few bits costs a step for each, and the
//! steps of all the scans are bounded by [`MAX_PASSES`] times the blocks.

mod color;
mod exif;
mod huffman;
mod idct;
mod smooth;

use color::Plane;
use huffman::{Bits, Huffman};

/// A decoded image: `width × height` RGBA pixels, row by row, not premultiplied (JPEGs are opaque, so alpha is
/// always 255).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The EXIF orientation, which the pixels haven't been turned to: 1 is upright; 2 mirrored left to right; 3
    /// turned 180°; 4 mirrored top to bottom; 5 mirrored along the diagonal from the top left (turn 90° clockwise
    /// and mirror left to right to show); 6 to be turned 90° clockwise to show; 7 mirrored along the other diagonal
    /// (turn 90° anticlockwise and mirror left to right); 8 to be turned 90° anticlockwise. 1 when the file has none
    /// or an invalid one.
    pub orientation: u8,
}

/// Why an image couldn't be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JpegError {
    /// It doesn't start as a JPEG does.
    NotJpeg,
    /// The data ended before the picture began.
    Truncated,
    Invalid(&'static str),
    /// A kind of JPEG this doesn't read, such as arithmetic coding or 12-bit samples.
    Unsupported(&'static str),
    /// More pixels than the limit.
    TooLarge,
}

impl std::fmt::Display for JpegError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JpegError::NotJpeg => write!(f, "not a JPEG"),
            JpegError::Truncated => write!(f, "the JPEG is cut short"),
            JpegError::Invalid(what) => write!(f, "invalid JPEG: {what}"),
            JpegError::Unsupported(what) => write!(f, "unsupported JPEG: {what}"),
            JpegError::TooLarge => write!(f, "the JPEG has too many pixels"),
        }
    }
}

impl std::error::Error for JpegError {}

/// The most pixels [`decode`] accepts: 64 million, 256 MB as RGBA.
pub const MAX_PIXELS: u64 = 1 << 26;

/// The most bytes [`decode`] and [`decode_with_limit`] may need at once: 512 MiB, twice the RGBA of the largest
/// picture. Samples, a progressive JPEG's coefficients (two bytes a sample, and a mask of eight bytes a block) and the
/// RGBA are counted together, so a four-component progressive picture near [`MAX_PIXELS`] is refused.
pub const MAX_MEMORY: u64 = 1 << 29;

/// Progressive files may hold as many scans as they like; real ones have about ten, and this stops a file made of
/// little but scan headers from making each go over the whole picture again and again: scans past it aren't read.
const MAX_SCANS: usize = 256;

/// How many times over the scans together may go through every block of the picture, a scan of any band going
/// through each of its blocks once. A progressive scan can cover thousands of blocks in a few bytes (an
/// end-of-band run), so the data's size doesn't bound the work; libjpeg's own progressive script goes through
/// each block four to six times, and this is several times that.
const MAX_PASSES: u64 = 32;

/// The place in a block, row by row, of each coefficient in the order they're stored (zigzag).
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29,
    22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The place in a block of the coefficient at zigzag place `k`, where a run in damaged data may take `k` up to 78:
/// past 63, the last place, as libjpeg's `jpeg_natural_order` has it.
fn natural(k: usize) -> usize {
    ZIGZAG.get(k).copied().unwrap_or(63)
}

/// Decodes a JPEG, refusing one of more than [`MAX_PIXELS`] pixels.
pub fn decode(data: &[u8]) -> Result<Image, JpegError> {
    decode_with_limit(data, MAX_PIXELS)
}

/// Decodes a JPEG, refusing one of more than `max_pixels` pixels.
pub fn decode_with_limit(data: &[u8], max_pixels: u64) -> Result<Image, JpegError> {
    decode_with_limits(data, max_pixels, MAX_MEMORY)
}

/// Decodes a JPEG, refusing one of more than `max_pixels` pixels or that would need more than `max_bytes` bytes at
/// once to decode.
pub fn decode_with_limits(data: &[u8], max_pixels: u64, max_bytes: u64) -> Result<Image, JpegError> {
    if data.len() < 2 || data[..2] != [0xFF, 0xD8] {
        return Err(JpegError::NotJpeg);
    }
    let mut d = Decoder::default();
    let mut at = 2;
    let mut ended = false;
    while let Some(marker) = next_marker(data, &mut at) {
        match marker {
            0xD9 => {
                ended = true;
                break;
            }
            // Markers without a segment: start of image, restarts out of place, TEM
            0xD8 | 0xD0..=0xD7 | 0x01 => continue,
            _ => {}
        }
        // A segment cut off by the end of the data loses only itself once a scan has been read: the
        // picture is finished with what the scans gave, as when a scan's own data is cut off
        let Some(len) = data.get(at..at + 2).map(|b| be16(b, 0)) else {
            if d.scans > 0 {
                break;
            }
            return Err(JpegError::Truncated);
        };
        if len < 2 {
            // libjpeg reads on after the length of a segment it passes over, and refuses one it reads
            if matches!(marker, 0xC0..=0xCF | 0xDA | 0xDB | 0xDD) {
                return Err(JpegError::Invalid("segment length"));
            }
            at += 2;
            continue;
        }
        let Some(body) = data.get(at + 2..at + len) else {
            if d.scans > 0 {
                break;
            }
            return Err(JpegError::Truncated);
        };
        at += len;
        match marker {
            0xC0..=0xC2 => d.frame(body, marker == 0xC2, max_pixels, max_bytes)?,
            0xC3 => return Err(JpegError::Unsupported("lossless JPEG")),
            0xC5..=0xC7 | 0xDE | 0xDF => return Err(JpegError::Unsupported("hierarchical JPEG")),
            0xC9..=0xCB | 0xCD..=0xCF => return Err(JpegError::Unsupported("arithmetic coding")),
            0xC4 => d.huffman_tables(body)?,
            0xDB => d.quantization_tables(body)?,
            0xDD => d.restart = body.get(..2).map(|b| be16(b, 0)).ok_or(JpegError::Invalid("DRI"))?,
            0xDA => match d.scan(body, data, at)? {
                Some(end) => at = end,
                None => break,
            },
            0xE0 => d.jfif |= body.starts_with(b"JFIF\0"),
            // The first EXIF segment says how the picture is turned, as Pillow and browsers take it; one without
            // a valid orientation says it's upright
            0xE1 if d.orientation == 0 && exif::is_exif(body) => d.orientation = exif::orientation(body).unwrap_or(1),
            0xEE if body.len() >= 12 && body.starts_with(b"Adobe") => d.adobe = Some(body[11]),
            _ => {}
        }
    }
    if d.scans == 0 {
        return Err(if ended && d.frame.is_some() { JpegError::Invalid("no scans") } else { JpegError::Truncated });
    }
    d.finish()
}

/// Moves `at` past the next marker and returns its code, skipping anything before it that isn't one.
fn next_marker(data: &[u8], at: &mut usize) -> Option<u8> {
    while *at < data.len() {
        if data[*at] == 0xFF {
            // Any number of 0xFF can fill the space before a marker
            while *at < data.len() && data[*at] == 0xFF {
                *at += 1;
            }
            let code = *data.get(*at)?;
            *at += 1;
            if code != 0 {
                return Some(code);
            }
        } else {
            *at += 1;
        }
    }
    None
}

fn be16(b: &[u8], at: usize) -> usize {
    u16::from_be_bytes([b[at], b[at + 1]]) as usize
}

struct Component {
    id: u8,
    h: usize,
    v: usize,
    /// The quantization table it names, and the table itself, copied when its first scan starts (as libjpeg does,
    /// so a table changed later doesn't change it).
    table: usize,
    quant: Option<[u16; 64]>,
    /// Blocks across and down, filling whole MCUs.
    blocks_w: usize,
    blocks_h: usize,
    /// Blocks across and down holding some of the picture: those a scan of this component alone covers.
    used_w: usize,
    used_h: usize,
    /// Its samples; for a progressive JPEG, filled from `coefs` once every scan is read. Empty until a scan of it
    /// starts (for a progressive JPEG, until the end), so a file that names a large picture costs nothing until its
    /// data is there.
    plane: Vec<u8>,
    /// A progressive JPEG's coefficients, 64 per block, as read (not yet dequantized); empty until a scan of it
    /// starts.
    coefs: Vec<i16>,
    /// For each of those blocks, which of its AC coefficients (bit k for zigzag place k) aren't 0, so a refinement's
    /// end-of-band run passes over a block with none in its band without going through it.
    nonzero: Vec<u64>,
    dc_pred: i32,
    /// How far a progressive JPEG's scans have read its first coefficients, for block smoothing.
    progress: smooth::Progress,
}

struct Frame {
    width: usize,
    height: usize,
    progressive: bool,
    components: Vec<Component>,
    hmax: usize,
    vmax: usize,
    mcus_x: usize,
    mcus_y: usize,
}

#[derive(Default)]
struct Decoder {
    quant: [Option<[u16; 64]>; 4],
    /// Huffman tables as DHT segments gave them, or why one isn't a table: as libjpeg, that's an error only once
    /// a scan uses it.
    dc: [Option<Result<Huffman, JpegError>>; 4],
    ac: [Option<Result<Huffman, JpegError>>; 4],
    /// MCUs between restart markers, or 0 for none.
    restart: usize,
    frame: Option<Frame>,
    jfif: bool,
    /// The colour transform of Adobe's APP14 segment.
    adobe: Option<u8>,
    /// Whether three components are named R, G and B, which libjpeg takes as RGB when nothing else says.
    rgb_ids: bool,
    /// The first EXIF segment's orientation, or 0 until one is read.
    orientation: u8,
    scans: usize,
    /// Scans begun, past the checks of their headers and of the work they'd do: libjpeg's `input_scan_number`.
    scans_begun: usize,
    /// The last MCU row any scan began an MCU in before its data ran out (libjpeg's `last_good_iMCU_row`).
    last_good_row: usize,
    /// Coefficients the scans to come may still go through, under [`MAX_PASSES`], each block they visit counted as
    /// all 64 of its coefficients.
    work_left: u64,
}

impl Decoder {
    /// SOF0, SOF1 or SOF2: the picture's size and components.
    fn frame(&mut self, body: &[u8], progressive: bool, max_pixels: u64, max_bytes: u64) -> Result<(), JpegError> {
        if self.frame.is_some() {
            return Err(JpegError::Invalid("second frame"));
        }
        if body.len() < 6 {
            return Err(JpegError::Invalid("SOF"));
        }
        if body[0] != 8 {
            return Err(JpegError::Unsupported("samples that aren't 8 bits"));
        }
        let (height, width, count) = (be16(body, 1), be16(body, 3), body[5] as usize);
        if height == 0 {
            return Err(JpegError::Unsupported("height given after the first scan (DNL)"));
        }
        match count {
            1 | 3 | 4 => {}
            2 => return Err(JpegError::Unsupported("two components")),
            _ => return Err(JpegError::Invalid("component count")),
        }
        if width == 0 || body.len() < 6 + 3 * count {
            return Err(JpegError::Invalid("SOF"));
        }
        if width as u64 * height as u64 > max_pixels {
            return Err(JpegError::TooLarge);
        }
        let mut specs: Vec<(u8, usize, usize, usize)> = Vec::new();
        for c in body[6..6 + 3 * count].chunks(3) {
            let (h, v) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
            // The quantization table is checked once a scan uses the component, as libjpeg checks it
            if !(1..=4).contains(&h) || !(1..=4).contains(&v) {
                return Err(JpegError::Invalid("component"));
            }
            specs.push((c[0], h, v, c[2] as usize));
        }
        self.rgb_ids = specs.iter().map(|s| s.0).eq(*b"RGB");
        let hmax = specs.iter().map(|s| s.1).max().unwrap_or(1);
        let vmax = specs.iter().map(|s| s.2).max().unwrap_or(1);
        let (mcus_x, mcus_y) = (width.div_ceil(8 * hmax), height.div_ceil(8 * vmax));
        // Whole MCUs can be much larger than the picture (a picture 1 pixel wide is 8 to 32 samples wide in
        // blocks), and they're what's allocated, so the memory they need is what's limited, before it's allocated
        let sizes: Vec<u64> = specs.iter().map(|s| (mcus_x * s.1 * 8) as u64 * (mcus_y * s.2 * 8) as u64).collect();
        if working_memory(&sizes, width as u64, height as u64, progressive).is_none_or(|bytes| bytes > byte_limit(max_bytes)) {
            return Err(JpegError::TooLarge);
        }
        self.work_left = sizes.iter().sum::<u64>().saturating_mul(MAX_PASSES);
        let components = specs
            .into_iter()
            .map(|(id, h, v, table)| {
                let (blocks_w, blocks_h) = (mcus_x * h, mcus_y * v);
                Component {
                    id,
                    h,
                    v,
                    table,
                    quant: None,
                    blocks_w,
                    blocks_h,
                    used_w: (width * h).div_ceil(hmax).div_ceil(8),
                    used_h: (height * v).div_ceil(vmax).div_ceil(8),
                    plane: Vec::new(),
                    coefs: Vec::new(),
                    nonzero: Vec::new(),
                    dc_pred: 0,
                    progress: smooth::Progress::default(),
                }
            })
            .collect();
        self.frame = Some(Frame { width, height, progressive, components, hmax, vmax, mcus_x, mcus_y });
        Ok(())
    }

    /// DQT: quantization tables, kept in natural order. Any precision but 0 is 16 bits, as libjpeg reads it.
    fn quantization_tables(&mut self, mut body: &[u8]) -> Result<(), JpegError> {
        while !body.is_empty() {
            let (precision, id) = ((body[0] >> 4).min(1), (body[0] & 15) as usize);
            if id > 3 {
                return Err(JpegError::Invalid("DQT"));
            }
            let size = 64 << precision;
            let values = body.get(1..1 + size).ok_or(JpegError::Invalid("DQT"))?;
            let mut table = [0u16; 64];
            for (k, &place) in ZIGZAG.iter().enumerate() {
                table[place] = if precision == 0 { values[k] as u16 } else { be16(values, 2 * k) as u16 };
            }
            self.quant[id] = Some(table);
            body = &body[1 + size..];
        }
        Ok(())
    }

    /// DHT: Huffman tables.
    fn huffman_tables(&mut self, mut body: &[u8]) -> Result<(), JpegError> {
        while !body.is_empty() {
            let (class, id) = (body[0] >> 4, (body[0] & 15) as usize);
            if class > 1 || id > 3 {
                return Err(JpegError::Invalid("DHT"));
            }
            let counts: &[u8; 16] = body.get(1..17).and_then(|c| c.try_into().ok()).ok_or(JpegError::Invalid("DHT"))?;
            let total: usize = counts.iter().map(|&c| c as usize).sum();
            let values = body.get(17..17 + total).ok_or(JpegError::Invalid("DHT"))?;
            let table = Some(Huffman::new(counts, values));
            if class == 0 {
                self.dc[id] = table;
            } else {
                self.ac[id] = table;
            }
            body = &body[17 + total..];
        }
        Ok(())
    }

    /// SOS: reads a scan whose entropy-coded data starts at `at`, returning where it ends, or `None` when it's
    /// one scan too many (over [`MAX_SCANS`] or [`MAX_PASSES`]): the picture is then made from the scans before it.
    fn scan(&mut self, header: &[u8], data: &[u8], at: usize) -> Result<Option<usize>, JpegError> {
        let frame = self.frame.as_mut().ok_or(JpegError::Invalid("scan before frame"))?;
        if self.scans == MAX_SCANS {
            return Ok(None);
        }
        self.scans += 1;
        let count = *header.first().ok_or(JpegError::Invalid("SOS"))? as usize;
        if !(1..=4).contains(&count) || header.len() < 4 + 2 * count {
            return Err(JpegError::Invalid("SOS"));
        }
        let (ss, se) = (header[1 + 2 * count] as usize, header[2 + 2 * count] as usize);
        let (ah, al) = ((header[3 + 2 * count] >> 4) as u32, (header[3 + 2 * count] & 15) as u32);
        let (ss, se) = if frame.progressive {
            if (ss == 0 && se != 0) || (ss > 0 && (se < ss || se > 63 || count != 1)) || al > 13 || ah > 13 {
                return Err(JpegError::Invalid("progressive scan"));
            }
            (ss, se)
        } else {
            (0, 63)
        };
        let dc_scan = ss == 0;
        let mut members: Vec<(usize, Huffman, Huffman)> = Vec::new();
        for c in header[1..1 + 2 * count].chunks(2) {
            // Components may share an id, as libjpeg takes them: each names the first with it not yet in the scan
            let index = (0..frame.components.len())
                .find(|&i| frame.components[i].id == c[0] && !members.iter().any(|m| m.0 == i))
                .ok_or(JpegError::Invalid("scan component"))?;
            let (dc, ac) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
            // Only the tables the scan reads are checked, as libjpeg checks them: one it won't use may be any
            // number, or missing, and an empty one stands in. A table 0 or 1 no DHT segment gave is the standard
            // one, as libjpeg takes it
            let needs_dc = dc_scan && (!frame.progressive || ah == 0);
            let needs_ac = !frame.progressive || !dc_scan;
            let table = |tables: &[Option<Result<Huffman, JpegError>>; 4], id: usize, is_dc: bool, needed: bool| {
                if !needed {
                    return Huffman::new(&[0; 16], &[]);
                }
                match tables.get(id) {
                    None => Err(JpegError::Invalid("scan tables")),
                    Some(Some(t)) => t.clone(),
                    Some(None) => huffman::standard(is_dc, id).ok_or(JpegError::Invalid("missing Huffman table")),
                }
            };
            let (dc, ac) = (table(&self.dc, dc, true, needs_dc)?, table(&self.ac, ac, false, needs_ac)?);
            let component = &mut frame.components[index];
            if component.quant.is_none() {
                component.quant = Some(self.quant.get(component.table).copied().flatten().ok_or(JpegError::Invalid("missing quantization table"))?);
            }
            component.dc_pred = 0;
            members.push((index, dc, ac));
        }
        // The scan's header is sound: only now are its components' buffers allocated
        for &(index, ..) in &members {
            let c = &mut frame.components[index];
            if frame.progressive {
                if c.coefs.is_empty() {
                    c.coefs = vec![0; c.size()];
                    c.nonzero = vec![0; c.size() / 64];
                }
            } else if c.plane.is_empty() {
                c.plane = c.grey();
            }
        }
        let scan = Scan { ss, se, ah, al, progressive: frame.progressive };
        let single = count == 1;
        let (across, down) = if single {
            let c = &frame.components[members[0].0];
            (c.used_w, c.used_h)
        } else {
            (frame.mcus_x, frame.mcus_y)
        };
        let total = across * down;
        // Every block the scan covers is charged before it's read, as a whole block whatever its band: going over
        // a block costs about the same for one coefficient as for 63, and an end-of-band run reads nothing for
        // thousands of blocks, so a narrow band charged by its width would let a scan go over every block for
        // next to nothing
        let blocks: usize = if single { total } else { members.iter().map(|m| frame.components[m.0].h * frame.components[m.0].v).sum::<usize>() * total };
        let work = blocks as u64 * 64;
        let Some(left) = self.work_left.checked_sub(work) else {
            return Ok(None);
        };
        self.work_left = left;
        self.scans_begun += 1;
        if frame.progressive {
            for &(index, ..) in &members {
                frame.components[index].progress.start_scan(self.scans_begun, ss, se, al);
            }
        }
        // The MCU row of each MCU, as libjpeg counts them for block smoothing: a scan of one component goes
        // through its blocks one by one, an MCU row being as many rows of them as it has in an MCU
        let rows_per_imcu = if single { frame.components[members[0].0].v } else { 1 };
        let interval = self.restart;
        let mut bits = Bits::new(data, at);
        let mut eobrun = 0u32;
        let mut mcu = 0;
        // The number of the restart marker expected next
        let mut marker = 0u8;
        // Whether the data ran out (libjpeg's `insufficient_data`): until a restart marker is found, the blocks
        // to come are left as they are
        let mut ran_out = false;
        while mcu < total {
            // As libjpeg, an MCU begun before the data ran out counts as read, before a restart marker is looked
            // for
            if !ran_out {
                self.last_good_row = mcu / across / rows_per_imcu;
            }
            if interval > 0 && mcu > 0 && mcu % interval == 0 {
                for &(index, ..) in &members {
                    frame.components[index].dc_pred = 0;
                }
                eobrun = 0;
                // Where the marker found isn't this interval's, the interval has no data: as in libjpeg, its first
                // MCU is read from zero bits unless the data had already run out, and the rest are left
                ran_out &= !bits.restart(marker);
                marker = (marker + 1) & 7;
            }
            if ran_out {
                if interval == 0 {
                    break;
                }
                mcu = (mcu / interval + 1) * interval;
                continue;
            }
            let (x, y) = (mcu % across, mcu / across);
            let mut result = Ok(());
            for (index, dc, ac) in &members {
                let c = &mut frame.components[*index];
                let (bw, bh) = if single { (1, 1) } else { (c.h, c.v) };
                for by in 0..bh {
                    for bx in 0..bw {
                        if result.is_ok() {
                            result = scan.block(&mut bits, dc, ac, c, x * bw + bx, y * bh + by, &mut eobrun);
                        }
                    }
                }
            }
            // The data ran out (the MCU it ran out in is kept, finished with zero bits, as libjpeg keeps it) or is
            // damaged: the rest of the interval is left as it is
            ran_out = result.is_err() || bits.exhausted();
            mcu += 1;
        }
        Ok(Some(bits.end()))
    }

    /// Turns what was read into RGBA.
    fn finish(self) -> Result<Image, JpegError> {
        let frame = self.frame.ok_or(JpegError::Invalid("no frame"))?;
        let (width, height) = (frame.width, frame.height);
        // libjpeg smooths a progressive picture whose first AC coefficients aren't all known exactly, as when it's
        // cut short (or here, when scans past `MAX_SCANS` or `MAX_PASSES` aren't read)
        let smoothed = frame.progressive && smooth::wanted(frame.components.iter().map(|c| (c.quant.as_ref(), &c.progress)));
        let mut planes = Vec::new();
        for mut c in frame.components {
            let stride = c.blocks_w * 8;
            if c.plane.is_empty() {
                c.plane = c.grey();
            }
            // Each component's coefficients are let go as soon as its samples are made, as `working_memory` counts
            let all = std::mem::take(&mut c.coefs);
            drop(std::mem::take(&mut c.nonzero));
            if frame.progressive
                && let Some(quant) = c.quant
                && !all.is_empty()
            {
                if smoothed {
                    let coefficients = smooth::Coefficients {
                        coefs: &all,
                        quant: &quant,
                        blocks_w: c.blocks_w,
                        used_w: c.used_w,
                        used_h: c.used_h,
                        v: c.v,
                        progress: c.progress.latched(self.scans_begun),
                    };
                    smooth::idct_smoothed(&coefficients, frame.mcus_y, self.last_good_row, &mut c.plane, stride);
                }
                for by in 0..c.blocks_h {
                    for bx in 0..c.blocks_w {
                        // Blocks holding some of the picture are smoothed; those only filling out MCUs aren't
                        // shown, and are made as they are
                        if smoothed && bx < c.used_w && by < c.used_h {
                            continue;
                        }
                        let at = (by * c.blocks_w + bx) * 64;
                        let coefs: [i32; 64] = std::array::from_fn(|i| all[at + i] as i32 * quant[i] as i32);
                        idct::idct(&coefs, &mut c.plane[by * 8 * stride + bx * 8..], stride);
                    }
                }
            }
            drop(all);
            planes.push(Plane {
                data: c.plane,
                stride,
                width: (width * c.h).div_ceil(frame.hmax),
                height: (height * c.v).div_ceil(frame.vmax),
                h: c.h,
                v: c.v,
            });
        }
        let mode = match planes.len() {
            1 => Mode::Grey,
            3 => match self.adobe {
                Some(0) => Mode::Rgb,
                Some(_) => Mode::Ycc,
                None if self.jfif => Mode::Ycc,
                None if self.rgb_ids => Mode::Rgb,
                None => Mode::Ycc,
            },
            _ if self.adobe == Some(2) => Mode::Ycck,
            _ => Mode::Cmyk,
        };
        let mut rgba = vec![255u8; width * height * 4];
        let mut rows = vec![vec![0u8; width]; planes.len()];
        for y in 0..height {
            for (row, plane) in rows.iter_mut().zip(&planes) {
                color::upsample_row(plane, frame.hmax, frame.vmax, y, row);
            }
            for x in 0..width {
                let s = |i: usize| rows[i].get(x).copied().unwrap_or(0);
                let rgb = match mode {
                    Mode::Grey => [s(0); 3],
                    Mode::Rgb => [s(0), s(1), s(2)],
                    Mode::Ycc => color::ycc_to_rgb(s(0), s(1), s(2)),
                    Mode::Cmyk => color::cmyk_to_rgb(s(0), s(1), s(2), s(3)),
                    Mode::Ycck => {
                        let [c, m, ye, k] = color::ycck_to_cmyk(s(0), s(1), s(2), s(3));
                        color::cmyk_to_rgb(c, m, ye, k)
                    }
                };
                let at = (y * width + x) * 4;
                rgba[at..at + 3].copy_from_slice(&rgb);
            }
        }
        let orientation = if self.orientation == 0 { 1 } else { self.orientation };
        Ok(Image { width: width as u32, height: height as u32, rgba, orientation })
    }
}

impl Component {
    /// Samples (or coefficients) in its whole blocks.
    fn size(&self) -> usize {
        self.blocks_w * self.blocks_h * 64
    }

    /// Its samples before any scan: the middle grey of all-zero coefficients, which blocks no scan reaches keep.
    fn grey(&self) -> Vec<u8> {
        vec![128; self.size()]
    }
}

/// The most bytes decoding may need at once: `max_bytes`, or less where this platform can't allocate that much in
/// one buffer (`isize::MAX` bytes, 2 GiB on a 32-bit one), so a raised limit can't let a size overflow. Every
/// buffer's size is then within it, and computed without overflowing a `usize`.
fn byte_limit(max_bytes: u64) -> u64 {
    max_bytes.min(isize::MAX as u64)
}

/// The most bytes decoding needs at once, given each component's samples in whole blocks, or `None` if it doesn't
/// fit in a `u64`. A sequential JPEG holds its samples and then the RGBA (and a row of each component). A
/// progressive one first holds two-byte coefficients for every sample and eight bytes a block saying which aren't 0,
/// then turns them into samples a component at a time, and then holds the samples and the RGBA.
fn working_memory(sizes: &[u64], width: u64, height: u64, progressive: bool) -> Option<u64> {
    let samples = sizes.iter().try_fold(0u64, |sum, &s| sum.checked_add(s))?;
    let rgba = width.checked_mul(height)?.checked_mul(4)?;
    let rows = width.checked_mul(sizes.len() as u64)?;
    let last = samples.checked_add(rgba)?.checked_add(rows)?;
    if !progressive {
        return Some(last);
    }
    let largest = sizes.iter().copied().max().unwrap_or(0);
    // Two bytes a coefficient, and a mask of eight bytes for each block of 64
    let coefs = samples.checked_mul(2)?.checked_add(samples / 8)?.checked_add(largest)?;
    Some(last.max(coefs))
}

enum Mode {
    Grey,
    Rgb,
    Ycc,
    Cmyk,
    Ycck,
}

/// What a scan holds: the coefficients from `ss` to `se` (zigzag order), and for progressive JPEGs, the bit
/// `al` they start at and whether this refines earlier bits (`ah` > 0).
struct Scan {
    ss: usize,
    se: usize,
    ah: u32,
    al: u32,
    progressive: bool,
}

impl Scan {
    /// Reads one block of component `c`, at `bx`, `by` in blocks. One the data ran out in is finished with the
    /// zero bits made up after it and kept, as libjpeg keeps it.
    #[allow(clippy::too_many_arguments)]
    fn block(&self, bits: &mut Bits, dc: &Huffman, ac: &Huffman, c: &mut Component, bx: usize, by: usize, eobrun: &mut u32) -> Result<(), JpegError> {
        if bx >= c.blocks_w || by >= c.blocks_h {
            return Ok(());
        }
        if !self.progressive {
            let quant = c.quant.unwrap_or([1; 64]);
            let mut coefs = [0i32; 64];
            baseline_block(bits, dc, ac, &mut c.dc_pred, &quant, &mut coefs)?;
            let stride = c.blocks_w * 8;
            idct::idct(&coefs, &mut c.plane[by * 8 * stride + bx * 8..], stride);
            return Ok(());
        }
        let index = by * c.blocks_w + bx;
        // Within a first pass's end-of-band run, the block is left as it is; within a refinement's, so is a block
        // with no coefficient in the band yet, which reads no bits
        let band = (u64::MAX >> (63 - self.se)) & (u64::MAX << self.ss);
        if self.ss > 0 && *eobrun > 0 && (self.ah == 0 || c.nonzero[index] & band == 0) {
            *eobrun -= 1;
            return Ok(());
        }
        #[cfg(test)]
        tests::BLOCKS_READ.with(|read| read.set(read.get() + 1));
        let block = &mut c.coefs[index * 64..index * 64 + 64];
        match (self.ss == 0, self.ah == 0) {
            (true, true) => {
                let s = bits.symbol(dc) as u32;
                if s > 15 {
                    return Err(JpegError::Invalid("DC size"));
                }
                c.dc_pred = c.dc_pred.wrapping_add(bits.value(s));
                block[0] = c.dc_pred.wrapping_shl(self.al) as i16;
            }
            (true, false) => {
                if bits.bit() {
                    block[0] |= 1 << self.al;
                }
            }
            (false, true) => ac_first(bits, ac, block, self.ss, self.se, self.al, eobrun),
            (false, false) => ac_refine(bits, ac, block, self.ss, self.se, self.al, eobrun),
        }
        if self.ss > 0 {
            c.nonzero[index] = (1..64).filter(|&k| block[ZIGZAG[k]] != 0).fold(0, |mask, k| mask | 1 << k);
        }
        Ok(())
    }
}

/// A sequential JPEG's block: its coefficients, dequantized, in natural order.
fn baseline_block(bits: &mut Bits, dc: &Huffman, ac: &Huffman, pred: &mut i32, quant: &[u16; 64], out: &mut [i32; 64]) -> Result<(), JpegError> {
    let s = bits.symbol(dc) as u32;
    if s > 15 {
        return Err(JpegError::Invalid("DC size"));
    }
    *pred = pred.wrapping_add(bits.value(s));
    // Coefficients are 16 bits in libjpeg, wrapping as they do there
    out[0] = *pred as i16 as i32 * quant[0] as i32;
    let mut k = 1;
    while k < 64 {
        let rs = bits.symbol(ac);
        let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
        if s == 0 {
            if r == 15 {
                k += 16;
                continue;
            }
            break;
        }
        // A run past the block's end (damaged data) still reads its value, as libjpeg does, which puts it in the
        // last coefficient
        k += r;
        let place = natural(k);
        out[place] = bits.value(s) as i16 as i32 * quant[place] as i32;
        k += 1;
    }
    Ok(())
}

/// A progressive scan's first pass over coefficients `ss..=se` of a block.
fn ac_first(bits: &mut Bits, ac: &Huffman, block: &mut [i16], ss: usize, se: usize, al: u32, eobrun: &mut u32) {
    if *eobrun > 0 {
        *eobrun -= 1;
        return;
    }
    let mut k = ss;
    while k <= se {
        let rs = bits.symbol(ac);
        let (r, s) = ((rs >> 4) as u32, (rs & 15) as u32);
        if s == 0 {
            if r < 15 {
                // The end of this block and of the next 2^r - 1 + (r more bits) blocks
                *eobrun = (1 << r) - 1 + bits.bits(r);
                break;
            }
            k += 16;
            continue;
        }
        // A run past the band (damaged data) still places its coefficient, where libjpeg puts it: at that place
        // if the block has one, or the last
        k += r as usize;
        block[natural(k)] = bits.value(s).wrapping_shl(al) as i16;
        k += 1;
    }
}

/// A progressive scan's refinement of coefficients `ss..=se`: a bit more of each one already started, and new
/// ones of ±1 at this bit.
fn ac_refine(bits: &mut Bits, ac: &Huffman, block: &mut [i16], ss: usize, se: usize, al: u32, eobrun: &mut u32) {
    let (plus, minus) = (1i16 << al, (-1i16).wrapping_shl(al));
    // A coefficient already started gets its next bit
    let refine = |bits: &mut Bits, coef: &mut i16| {
        if bits.bit() && *coef & plus == 0 {
            *coef = coef.wrapping_add(if *coef >= 0 { plus } else { minus });
        }
    };
    let mut k = ss;
    if *eobrun == 0 {
        while k <= se {
            let rs = bits.symbol(ac);
            let (mut r, s) = ((rs >> 4) as i32, rs & 15);
            let mut value = 0i16;
            if s != 0 {
                // A new coefficient: always ±1 at this bit
                value = if bits.bit() { plus } else { minus };
            } else if r != 15 {
                *eobrun = (1 << r) + bits.bits(r as u32);
                break;
            }
            // Skip r coefficients still zero (refining the started ones on the way), then place the new one
            while k <= se {
                let coef = &mut block[ZIGZAG[k]];
                if *coef != 0 {
                    refine(bits, coef);
                } else {
                    if r == 0 {
                        break;
                    }
                    r -= 1;
                }
                k += 1;
            }
            if value != 0 {
                // Past the band (damaged data), it goes where libjpeg puts it, as in `ac_first`
                block[natural(k)] = value;
            }
            k += 1;
        }
    }
    if *eobrun > 0 {
        // Within an end-of-band run: only the started coefficients get a bit
        while k <= se {
            let coef = &mut block[ZIGZAG[k]];
            if *coef != 0 {
                refine(bits, coef);
            }
            k += 1;
        }
        *eobrun -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 16] = [
        "baseline_444",
        "baseline_422",
        "baseline_420",
        "baseline_411",
        "baseline_440",
        "mixed_factors",
        "odd_factors",
        "grayscale",
        "progressive_420",
        "progressive_444",
        "progressive_gray",
        "restart_420",
        "restart_progressive",
        "cmyk",
        "ycck",
        "orientation6",
    ];

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// The largest and the mean difference of any channel between our decode and Pillow's.
    fn difference(name: &str) -> (u8, f64) {
        let image = decode(&fixture(&format!("{name}.jpg"))).unwrap();
        let expected = fixture(&format!("{name}.rgba"));
        assert_eq!((image.width, image.height), (37, 23), "{name}");
        assert_eq!(image.rgba.len(), expected.len(), "{name}");
        let diffs: Vec<u8> = image.rgba.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).collect();
        (*diffs.iter().max().unwrap(), diffs.iter().map(|&d| d as f64).sum::<f64>() / diffs.len() as f64)
    }

    #[test]
    fn every_fixture_matches_pillows_decode() {
        // Pillow decodes with libjpeg-turbo, whose IDCT, upsampling and colour conversion this follows step for
        // step, and every fixture comes out the same, to the level. JPEG decoders may differ, though (the standard
        // only bounds an IDCT's error, and upsampling is the decoder's choice), and a fixture made again with
        // another libjpeg-turbo may round differently, so a difference of up to 2 per channel is allowed, and the
        // mean must stay well under 1.
        for name in NAMES {
            let (max, mean) = difference(name);
            println!("{name}: max {max}, mean {mean:.4}");
            assert!(max <= 2 && mean < 0.25, "{name}: max {max}, mean {mean}");
        }
    }

    #[test]
    fn progressive_pictures_cut_short_are_smoothed_as_libjpeg_smooths_them() {
        // Cut in the first scan (some DC values only), after the second, and in a later scan's data: libjpeg-turbo
        // estimates the first AC coefficients not yet known from the DC values around each block, and without
        // that, these differ from its decode by 4 to 115 a channel
        for base in ["progressive_420", "progressive_444", "progressive_gray", "restart_progressive"] {
            for cut in ["dc_cut", "2scans", "cut"] {
                let name = format!("{base}_{cut}");
                let (max, mean) = difference(&name);
                assert!(max <= 2 && mean < 0.25, "{name}: max {max}, mean {mean}");
            }
        }
    }

    #[test]
    fn narrow_pictures_with_half_height_chroma_match_pillows_decode() {
        // 1 and 2 pixels wide, chroma at half height (4:4:0): libjpeg filters it however narrow the picture is
        for width in [1, 2] {
            let name = format!("narrow{width}_440");
            let image = decode(&fixture(&format!("{name}.jpg"))).unwrap();
            let expected = fixture(&format!("{name}.rgba"));
            assert_eq!((image.width, image.height), (width, 23), "{name}");
            let max = image.rgba.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(image.rgba.len() == expected.len() && max <= 2, "{name}: max {max}");
        }
    }

    /// Decodes a fixture that isn't 37 × 23 and checks it against Pillow's decode, to 2 a channel.
    fn matches_pillow(name: &str, width: u32, height: u32) {
        let image = decode(&fixture(&format!("{name}.jpg"))).unwrap_or_else(|e| panic!("{name}: {e}"));
        let expected = fixture(&format!("{name}.rgba"));
        assert_eq!((image.width, image.height), (width, height), "{name}");
        let max = image.rgba.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(image.rgba.len() == expected.len() && max <= 2, "{name}: max {max}");
    }

    /// Where the header of the first scan of `file` starts (after its length).
    fn first_scan(file: &[u8]) -> usize {
        file.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap() + 4
    }

    #[test]
    fn tables_no_dht_segment_gave_are_the_standard_ones() {
        // A baseline picture with its DHT segments taken out, as Motion-JPEG frames leave them out: libjpeg uses the
        // standard tables of the JPEG standard's Annex K, luminance for table 0 and chrominance for table 1
        matches_pillow("no_dht", 64, 48);
        // There are none for tables 2 and 3
        let mut file = fixture("no_dht.jpg");
        let scan = first_scan(&file);
        assert_eq!(file[scan], 3);
        file[scan + 2] = 0x22;
        assert_eq!(decode(&file), Err(JpegError::Invalid("missing Huffman table")));
    }

    #[test]
    fn only_the_tables_a_scan_reads_are_checked() {
        // A scan refining DC coefficients names DC table 6 and AC table 5, which it never reads: libjpeg doesn't
        // check them
        matches_pillow("unused_table", 34, 10);
        // A table the scan does read is checked: here a baseline scan's AC table
        let mut file = fixture("baseline_444.jpg");
        let scan = first_scan(&file);
        file[scan + 2] = 0x04;
        assert_eq!(decode(&file), Err(JpegError::Invalid("scan tables")));
        file[scan + 2] = 0x40;
        assert_eq!(decode(&file), Err(JpegError::Invalid("scan tables")));
    }

    /// `jpeg` with APP1 segments of `bodies` put in after its start.
    fn with_app1(jpeg: &[u8], bodies: &[&[u8]]) -> Vec<u8> {
        let mut out = jpeg[..2].to_vec();
        for body in bodies {
            out.extend_from_slice(&[0xFF, 0xE1]);
            out.extend_from_slice(&(body.len() as u16 + 2).to_be_bytes());
            out.extend_from_slice(body);
        }
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    /// EXIF data whose first directory holds only an orientation of `value`, or with `tag` 0, no orientation.
    fn exif(value: u8, tag: bool) -> Vec<u8> {
        let mut d = b"Exif\0\0MM\0*\0\0\0\x08\0\x01".to_vec();
        d.extend_from_slice(if tag { &[0x01, 0x12] } else { &[0x01, 0x0F] });
        d.extend_from_slice(&[0, 3, 0, 0, 0, 1, 0, value, 0, 0, 0, 0, 0, 0]);
        d
    }

    #[test]
    fn the_first_exif_segment_gives_the_orientation() {
        // Orientation 6, its header written twice, then 3: Pillow (ImageOps.exif_transpose) turns it 90° clockwise
        let image = decode(&fixture("two_exif.jpg")).unwrap();
        assert_eq!((image.width, image.height, image.orientation), (13, 9, 6));
        matches_pillow("two_exif", 13, 9);
        let jpeg = fixture("baseline_444.jpg");
        let orientation = |bodies: &[&[u8]]| decode(&with_app1(&jpeg, bodies)).unwrap().orientation;
        assert_eq!(orientation(&[&exif(6, true), &exif(3, true)]), 6);
        // A first EXIF segment with no orientation, or one that isn't valid, says the picture is upright
        assert_eq!(orientation(&[&exif(6, false), &exif(3, true)]), 1);
        assert_eq!(orientation(&[&exif(9, true), &exif(3, true)]), 1);
        // An APP1 segment that isn't EXIF doesn't count
        assert_eq!(orientation(&[b"http://ns.adobe.com/xap/1.0/\0<x/>", &exif(8, true)]), 8);
    }

    #[test]
    fn orientation_is_read_but_not_applied() {
        let image = decode(&fixture("orientation6.jpg")).unwrap();
        assert_eq!((image.width, image.height, image.orientation), (37, 23, 6));
        assert_eq!(decode(&fixture("baseline_444.jpg")).unwrap().orientation, 1);
    }

    #[test]
    fn too_large_or_not_a_jpeg_is_refused() {
        assert_eq!(decode_with_limit(&fixture("baseline_420.jpg"), 37 * 23 - 1), Err(JpegError::TooLarge));
        assert!(decode_with_limit(&fixture("baseline_420.jpg"), 37 * 23).is_ok());
        assert_eq!(decode(b"GIF89a...."), Err(JpegError::NotJpeg));
        assert_eq!(decode(b""), Err(JpegError::NotJpeg));
        assert_eq!(decode(&[0xFF, 0xD8]), Err(JpegError::Truncated));
        // A frame of 65535 × 65535 is refused before anything is allocated
        let huge = [0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 0xFF, 0xFF, 0xFF, 0xFF, 1, 1, 0x11, 0, 0xFF, 0xD9];
        assert_eq!(decode(&huge), Err(JpegError::TooLarge));
    }

    #[test]
    fn pictures_needing_too_much_memory_are_refused_before_allocating() {
        // 8192 × 8192 is within the pixel limit, but four progressive components need 512 MiB of coefficients
        // and 64 MiB of samples
        let cmyk = [
            0xFF, 0xD8, 0xFF, 0xC2, 0, 20, 8, 0x20, 0, 0x20, 0, 4, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 4, 0x11, 0, 0xFF, 0xD9,
        ];
        assert_eq!(decode(&cmyk), Err(JpegError::TooLarge));
        // Three sequential ones fit
        let ycc = [0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 0x20, 0, 0x20, 0, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 0xFF, 0xD9];
        assert_eq!(decode(&ycc), Err(JpegError::Invalid("no scans")));
        // A smaller budget refuses a small picture, and one large enough decodes it
        let data = fixture("progressive_444.jpg");
        let sizes = [40 * 24; 3];
        let needed = working_memory(&sizes, 37, 23, true).unwrap();
        // Two bytes a coefficient and eight a block for the mask, then the first component's samples
        assert_eq!(needed, 3 * 960 * 2 + 3 * 15 * 8 + 960);
        assert_eq!(decode_with_limits(&data, MAX_PIXELS, needed - 1), Err(JpegError::TooLarge));
        let image = decode_with_limits(&data, MAX_PIXELS, needed).unwrap();
        // Buffers made only once a scan starts still give the same picture, progressive or not
        let expected = fixture("progressive_444.rgba");
        assert!(image.rgba.iter().zip(&expected).all(|(a, b)| a.abs_diff(*b) <= 2));
        let (max, _) = difference("baseline_420");
        assert!(max <= 2, "{max}");
        assert_eq!(working_memory(&[u64::MAX, 1], 1, 1, false), None);
    }

    #[test]
    fn whole_mcus_are_limited_by_the_memory_they_need_not_the_pixel_limit() {
        // 1 × 65,535 sampled 4 × 1, 1 × 1 and 1 × 1: whole MCUs make 3,145,728 samples, 48 times the pixels, but
        // a few megabytes fit the memory limit, so the pixel limit alone doesn't refuse it
        let tall = [0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 0xFF, 0xFF, 0, 1, 3, 1, 0x41, 0, 2, 0x11, 0, 3, 0x11, 0, 0xFF, 0xD9];
        assert_eq!(decode_with_limit(&tall, 65_535), Err(JpegError::Invalid("no scans")));
        assert_eq!(decode_with_limit(&tall, 65_534), Err(JpegError::TooLarge));
        // Their memory is what's refused
        let needed = working_memory(&[32 * 65_536, 8 * 65_536, 8 * 65_536], 1, 65_535, false).unwrap();
        assert_eq!(decode_with_limits(&tall, 65_535, needed), Err(JpegError::Invalid("no scans")));
        assert_eq!(decode_with_limits(&tall, 65_535, needed - 1), Err(JpegError::TooLarge));
    }

    /// A progressive grey 8 × 8 picture (one block) of `scans` scans of its 63 AC coefficients, each with no data:
    /// every scan covers the whole picture in no bytes at all.
    fn ac_scans(scans: usize) -> Vec<u8> {
        band_scans(scans, 1, 63)
    }

    /// Like [`ac_scans`], each scan of the band `ss..=se`.
    fn band_scans(scans: usize, ss: u8, se: u8) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xC2, 0, 11, 8, 0, 8, 0, 8, 1, 1, 0x11, 0];
        data.extend([0xFF, 0xDB, 0, 67, 0]);
        data.extend([1; 64]);
        // An AC table of one code: end of band
        data.extend([0xFF, 0xC4, 0, 20, 0x10, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        for _ in 0..scans {
            data.extend([0xFF, 0xDA, 0, 8, 1, 1, 0x00, ss, se, 0x00]);
        }
        data.extend([0xFF, 0xD9]);
        data
    }

    /// Decodes `data`, giving the picture's size and how many blocks its progressive scans went through.
    fn size_and_blocks_read(data: &[u8]) -> (Result<(u32, u32), JpegError>, u64) {
        BLOCKS_READ.with(|read| read.set(0));
        let size = decode(data).map(|i| (i.width, i.height));
        (size, BLOCKS_READ.with(|read| read.get()))
    }

    #[test]
    fn scans_may_go_through_the_picture_only_so_many_times() {
        // 64 coefficients, 32 times over: 32 scans of 63 fit, and the 33rd isn't read, though they're under
        // MAX_SCANS; the picture is made from the scans before it, as libjpeg would show all of them
        assert_eq!(size_and_blocks_read(&ac_scans(32)), (Ok((8, 8)), 32));
        assert_eq!(size_and_blocks_read(&ac_scans(33)), (Ok((8, 8)), 32));
    }

    #[test]
    fn narrow_bands_are_charged_as_whole_blocks() {
        // Going over a block costs about the same whatever its band, so a scan of one coefficient is charged the
        // whole block: 32 such scans are read and the 33rd isn't, as with scans of 63, and of a file of 255 of them
        // (a few bytes each, as end-of-band runs make them for any size of picture) only 32 are read
        for (ss, se) in [(63, 63), (1, 1), (5, 9)] {
            assert_eq!(size_and_blocks_read(&band_scans(32, ss, se)), (Ok((8, 8)), 32), "{ss}..={se}");
            assert_eq!(size_and_blocks_read(&band_scans(33, ss, se)), (Ok((8, 8)), 32), "{ss}..={se}");
        }
        assert_eq!(size_and_blocks_read(&band_scans(255, 63, 63)), (Ok((8, 8)), 32));
    }

    #[test]
    fn scans_past_max_scans_are_not_read() {
        // A 32 × 32 picture of three components, the first 4 × 4 times the others: scans of the second alone each
        // cover one block of the 18, so passes let 576 of them through, and it's the scan count that stops the
        // 257th. Each refines the DC coefficient's lowest bit, reading a bit for the block.
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xC2, 0, 17, 8, 0, 32, 0, 32, 3, 1, 0x44, 0, 2, 0x11, 0, 3, 0x11, 0];
        data.extend([0xFF, 0xDB, 0, 67, 0]);
        data.extend([1; 64]);
        for _ in 0..300 {
            data.extend([0xFF, 0xDA, 0, 8, 1, 2, 0x00, 0, 0, 0x10, 0x00]);
        }
        data.extend([0xFF, 0xD9]);
        assert_eq!(size_and_blocks_read(&data), (Ok((32, 32)), MAX_SCANS as u64));
    }

    #[test]
    fn memory_is_limited_to_what_the_platform_can_allocate() {
        assert_eq!(byte_limit(1000), 1000);
        assert_eq!(byte_limit(u64::MAX), isize::MAX as u64);
        // A grey 65535 × 65535 picture needs more than a 32-bit platform can allocate, so with the limits raised
        // it is refused there rather than overflowing its sizes
        let side = 65535u64.div_ceil(8) * 8;
        let needed = working_memory(&[side * side], 65535, 65535, false).unwrap();
        assert!(needed > u32::MAX as u64);
        assert_eq!(needed > byte_limit(u64::MAX), usize::BITS == 32);
    }

    /// Where the `n`th scan's SOS marker is in `data`.
    fn sos(data: &[u8], n: usize) -> usize {
        data.windows(2).enumerate().filter(|(_, w)| *w == [0xFF, 0xDA]).nth(n).unwrap().0
    }

    #[test]
    fn a_segment_cut_off_after_a_scan_keeps_the_picture() {
        let data = fixture("progressive_444.jpg");
        let second = sos(&data, 1);
        // Cut within the second scan's length, then within its header
        for cut in [second + 3, second + 6] {
            let image = decode(&data[..cut]).unwrap();
            assert_eq!((image.width, image.height, image.rgba.len()), (37, 23, 37 * 23 * 4), "cut at {cut}");
        }
        // Before the first scan, a segment cut off is still an error
        let data = fixture("baseline_444.jpg");
        let first = sos(&data, 0);
        assert_eq!(decode(&data[..first + 6]), Err(JpegError::Truncated));
        assert_eq!(decode(&data[..first + 3]), Err(JpegError::Truncated));
    }

    /// A table of two one-bit codes: 0 for `first`, 1 for `second`.
    fn two_symbols(first: u8, second: u8) -> Huffman {
        let mut counts = [0u8; 16];
        counts[0] = 2;
        Huffman::new(&counts, &[first, second]).unwrap()
    }

    #[test]
    fn coefficients_past_the_band_go_where_libjpeg_puts_them() {
        // Band 1..=2: a run of 3 zeros then a coefficient lands at 4, outside it, where libjpeg puts it
        let ac = two_symbols(0x31, 0x00);
        let data = [0b0100_0000, 0, 0, 0];
        let mut block = [0i16; 64];
        let mut eobrun = 0;
        ac_first(&mut Bits::new(&data, 0), &ac, &mut block, 1, 2, 0, &mut eobrun);
        assert_eq!(block[ZIGZAG[4]], 1);
        // A run of 15 from 63 takes it to 78, past the block, and it goes in the last place
        let ac = two_symbols(0xF1, 0x00);
        let mut block = [0i16; 64];
        ac_first(&mut Bits::new(&data, 0), &ac, &mut block, 63, 63, 0, &mut eobrun);
        assert_eq!(block[63], 1);
        // A refinement placing a new coefficient after skipping past the band puts it at the place after the band
        let ac = two_symbols(0x21, 0x00);
        let mut block = [0i16; 64];
        ac_refine(&mut Bits::new(&data, 0), &ac, &mut block, 1, 2, 0, &mut eobrun);
        assert_eq!(block[ZIGZAG[3]], 1);
        assert_eq!(block.iter().filter(|&&c| c != 0).count(), 1);
    }

    /// Decodes a damaged fixture of `damaged.py` and checks it against libjpeg-turbo's decode, which recovers.
    fn matches_libjpeg(name: &str) {
        let image = decode(&fixture(&format!("{name}.jpg"))).unwrap_or_else(|e| panic!("{name}: {e}"));
        let expected = fixture(&format!("{name}.rgba"));
        assert_eq!((image.width, image.height), (32, 8), "{name}");
        let max = image.rgba.iter().zip(&expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(image.rgba.len() == expected.len() && max <= 2, "{name}: max {max}");
    }

    #[test]
    fn runs_past_the_block_or_band_decode_as_libjpeg_does() {
        // The value is read and the block goes on, rather than the data being read out of step with it (a
        // sequential block) or the scan given up (progressive ones)
        matches_libjpeg("run_past_block");
        matches_libjpeg("run_past_band_first");
        matches_libjpeg("run_past_band_refine");
    }

    #[test]
    fn a_code_not_in_its_table_decodes_as_libjpeg_does() {
        matches_libjpeg("code_not_in_table");
    }

    #[test]
    fn quantization_tables_of_any_precision_but_0_are_16_bits() {
        matches_libjpeg("dqt_precision");
    }

    #[test]
    fn restart_markers_lost_or_out_of_place_are_resynced_as_libjpeg_does() {
        // The intervals after a lost marker aren't read from the data of the one before
        matches_libjpeg("restart_lost");
        matches_libjpeg("restart_behind");
    }

    #[test]
    fn fill_bytes_before_a_stuffed_zero_are_a_data_byte() {
        matches_libjpeg("fill_before_stuffing");
    }

    #[test]
    fn components_may_share_an_id() {
        matches_libjpeg("shared_ids");
    }

    #[test]
    fn segments_and_tables_libjpeg_passes_over_are_passed_over() {
        // A segment too short for its length, which libjpeg reads on after, a Huffman table no scan uses that
        // can't be one, and a component no scan reads naming a quantization table there can't be
        matches_libjpeg("short_segment");
        matches_libjpeg("unused_bad_table");
        matches_libjpeg("unscanned_component");
    }

    /// A component of one block, as a scan of it starts: grey samples, or for a progressive scan, coefficients.
    fn one_block(coefs: [i16; 64]) -> Component {
        Component {
            id: 1,
            h: 1,
            v: 1,
            table: 0,
            quant: Some([1; 64]),
            blocks_w: 1,
            blocks_h: 1,
            used_w: 1,
            used_h: 1,
            plane: vec![128; 64],
            coefs: coefs.to_vec(),
            nonzero: vec![(1..64).filter(|&k| coefs[ZIGZAG[k]] != 0).fold(0, |mask, k| mask | 1 << k)],
            dc_pred: 0,
            progress: smooth::Progress::default(),
        }
    }

    #[test]
    fn a_block_the_data_ran_out_in_is_kept_as_libjpeg_keeps_it() {
        // Finished with zero bits, and the rest of the scan left grey
        matches_libjpeg("cut_in_block");
        // A sequential block: code 1 is a DC difference of 8 bits, of which the data holds 7; a made-up zero bit
        // finishes it, and the AC table's code 0 ends it
        let (dc, ac) = (two_symbols(0, 8), two_symbols(0x00, 0x00));
        let sequential = Scan { ss: 0, se: 63, ah: 0, al: 0, progressive: false };
        let mut c = one_block([0; 64]);
        let mut eobrun = 0;
        let mut bits = Bits::new(&[0b1011_1111], 0);
        assert_eq!(sequential.block(&mut bits, &dc, &ac, &mut c, 0, 0, &mut eobrun), Ok(()));
        assert!(bits.exhausted());
        // 0b0111_1110, its last bit made up, is a difference of 126 - 255 = -129, about 16 levels under grey
        assert_eq!(c.plane, [112; 64]);
    }

    thread_local! {
        /// How many blocks progressive scans went through on this test's thread, rather than passing over.
        pub(super) static BLOCKS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// Writes bits highest first, as a scan's data holds them, with a zero stuffed after each 0xFF.
    struct Writer {
        out: Vec<u8>,
        acc: u32,
        count: u32,
    }

    impl Writer {
        fn put(&mut self, v: u32, n: u32) {
            for i in (0..n).rev() {
                self.acc = self.acc << 1 | (v >> i & 1);
                self.count += 1;
                if self.count == 8 {
                    self.out.push(self.acc as u8);
                    if self.acc as u8 == 0xFF {
                        self.out.push(0);
                    }
                    (self.acc, self.count) = (0, 0);
                }
            }
        }

        /// Pads the last byte with 1 bits, as encoders do.
        fn finish(mut self) -> Vec<u8> {
            while self.count != 0 {
                self.put(1, 1);
            }
            self.out
        }
    }

    /// A progressive picture of `components` components, 1 × 1 each, made of `scans` refinement scans of AC
    /// coefficients 1 to 63, taking the components in turn. Its AC table has one code, a single bit for an
    /// end-of-band run of 2^14 + 14 more bits, so each scan covers 32,767 blocks in 15 bits.
    fn refine_scans(width: u16, height: u16, components: u8, scans: usize) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xDB, 0, 67, 0];
        data.extend([1; 64]);
        data.extend([0xFF, 0xC2, 0, 8 + 3 * components, 8]);
        data.extend(height.to_be_bytes());
        data.extend(width.to_be_bytes());
        data.push(components);
        for c in 0..components {
            data.extend([1 + c, 0x11, 0]);
        }
        data.extend([0xFF, 0xC4, 0, 20, 0x10, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xE0]);
        let blocks = (width as usize).div_ceil(8) * (height as usize).div_ceil(8);
        for scan in 0..scans {
            data.extend([0xFF, 0xDA, 0, 8, 1, 1 + (scan % components as usize) as u8, 0x00, 1, 63, 0x10]);
            let mut bits = Writer { out: Vec::new(), acc: 0, count: 0 };
            for _ in 0..blocks.div_ceil(32_767) {
                bits.put(0, 1);
                bits.put(0x3FFF, 14);
            }
            data.extend(bits.finish());
        }
        data.extend([0xFF, 0xD9]);
        data
    }

    #[test]
    fn refinement_runs_pass_over_blocks_with_nothing_to_refine() {
        // 96 scans of three 512 × 512 components, each one end-of-band run over the component's 4,096 blocks in
        // 15 bits: the blocks have no coefficients yet, so only the block each run is read in is gone through
        let data = refine_scans(512, 512, 3, 96);
        BLOCKS_READ.with(|read| read.set(0));
        let image = decode(&data).unwrap();
        assert!(image.rgba.chunks(4).all(|p| p == [128, 128, 128, 255]));
        let read = BLOCKS_READ.with(|read| read.get());
        assert_eq!(read, 96);
        // Every block a scan goes through reads at least a bit of the data
        assert!(read <= 8 * data.len() as u64, "{read} blocks from {} bytes", data.len());
    }

    #[test]
    fn refinement_runs_still_refine_coefficients_already_started() {
        // A block with coefficients in the band, within a run, gets a bit for each; one with none in the band
        // passes; and a first pass's run passes over a block whatever it holds
        let refine = Scan { ss: 1, se: 5, ah: 1, al: 0, progressive: true };
        let mut started = [0i16; 64];
        started[ZIGZAG[3]] = 2;
        started[ZIGZAG[9]] = -2;
        let ac = two_symbols(0x00, 0x01);
        let mut c = one_block(started);
        let mut eobrun = 2;
        // The bit for coefficient 3 is 1: it becomes 3; 9 is outside the band
        refine.block(&mut Bits::new(&[0b1000_0000, 0], 0), &two_symbols(0, 1), &ac, &mut c, 0, 0, &mut eobrun).unwrap();
        assert_eq!((c.coefs[ZIGZAG[3]], c.coefs[ZIGZAG[9]], eobrun), (3, -2, 1));
        let outside = Scan { ss: 6, se: 8, ..refine };
        BLOCKS_READ.with(|read| read.set(0));
        outside.block(&mut Bits::new(&[], 0), &two_symbols(0, 1), &ac, &mut c, 0, 0, &mut eobrun).unwrap();
        assert_eq!((eobrun, BLOCKS_READ.with(|read| read.get())), (0, 0));
        assert_eq!(c.nonzero[0], 1 << 3 | 1 << 9);
    }

    /// Counts the bytes this thread holds, and the most it has held, so tests can see what decoding needs at once.
    struct Counting;

    thread_local! {
        static HELD: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    }

    fn hold(more: usize, less: usize) {
        let _ = HELD.try_with(|held| {
            let (now, peak) = held.get();
            let now = (now + more).saturating_sub(less);
            held.set((now, peak.max(now)));
        });
    }

    // SAFETY: every call is passed on to the system allocator unchanged; only sizes are counted.
    unsafe impl std::alloc::GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            hold(layout.size(), 0);
            unsafe { std::alloc::System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
            hold(0, layout.size());
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
            // Both are held while the bytes move
            hold(new_size, 0);
            hold(0, layout.size());
            unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static COUNTING: Counting = Counting;

    /// The most bytes held at once while `f` runs, beyond what was held before it.
    fn peak_of<T>(f: impl FnOnce() -> T) -> (T, u64) {
        let before = HELD.with(|held| {
            let (now, _) = held.get();
            held.set((now, now));
            now
        });
        let value = f();
        (value, (HELD.with(|held| held.get().1) - before) as u64)
    }

    #[test]
    fn a_progressive_picture_holds_no_more_than_its_working_memory() {
        // Three 512 × 512 components: their coefficients and masks, then the first one's samples, are the most
        // held at once, and the budget counted before allocating covers them, with a little for the tables
        let data = refine_scans(512, 512, 3, 3);
        let (image, peak) = peak_of(|| decode(&data).unwrap());
        assert_eq!(image.rgba.len(), 512 * 512 * 4);
        let budget = working_memory(&[512 * 512; 3], 512, 512, true).unwrap();
        assert!(peak <= budget + 16 * 1024, "{peak} bytes held at once, for a budget of {budget}");
        assert!(peak > budget - 64 * 1024, "{peak} bytes held at once, for a budget of {budget}");
        assert_eq!(decode_with_limits(&data, MAX_PIXELS, budget - 1), Err(JpegError::TooLarge));
    }

    #[test]
    fn unsupported_kinds_say_so() {
        let mut data = fixture("baseline_444.jpg");
        let sof = data.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        for (code, what) in [(0xC9, "arithmetic coding"), (0xC3, "lossless JPEG"), (0xC5, "hierarchical JPEG")] {
            data[sof + 1] = code;
            assert_eq!(decode(&data), Err(JpegError::Unsupported(what)));
        }
        data[sof + 1] = 0xC0;
        data[sof + 4] = 12;
        assert!(matches!(decode(&data), Err(JpegError::Unsupported(_))));
    }

    #[test]
    fn cut_short_files_never_panic() {
        for name in NAMES {
            let data = fixture(&format!("{name}.jpg"));
            let step = if ["baseline_420", "progressive_444", "restart_progressive", "ycck"].contains(&name) { 1 } else { 7 };
            for len in (0..data.len()).step_by(step) {
                let _ = decode(&data[..len]);
            }
        }
        // Cut in the middle of the picture's data, a file still decodes, the rest of it grey
        let data = fixture("baseline_444.jpg");
        let image = decode(&data[..data.len() - 200]).unwrap();
        assert_eq!(image.rgba.len(), 37 * 23 * 4);
    }

    /// A small, fixed pseudo-random sequence (xorshift), so the tests are the same every run.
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
    fn garbage_never_panics() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        for len in [0, 1, 2, 3, 10, 100, 1000, 5000] {
            for start in [&[][..], &[0xFF, 0xD8][..], &[0xFF, 0xD8, 0xFF, 0xC2, 0, 17, 8, 0, 16, 0, 16, 3][..]] {
                let mut data = start.to_vec();
                data.extend((0..len).map(|_| random.next() as u8));
                let _ = decode(&data);
            }
        }
    }

    #[test]
    fn damaged_fixtures_never_panic() {
        let mut random = Random(0x2545_F491_4F6C_DD1D);
        for name in NAMES {
            let original = fixture(&format!("{name}.jpg"));
            for _ in 0..300 {
                let mut data = original.clone();
                for _ in 0..1 + random.next() % 4 {
                    let at = (random.next() % data.len() as u64) as usize;
                    data[at] = match random.next() % 4 {
                        0 => 0xFF,
                        1 => 0,
                        _ => random.next() as u8,
                    };
                }
                let _ = decode_with_limit(&data, 1 << 20);
            }
        }
    }

    #[test]
    fn restart_markers_let_damaged_data_recover() {
        // Damage the start of the first restart interval's data: later intervals still decode as they should
        let mut data = fixture("restart_420.jpg");
        let expected = fixture("restart_420.rgba");
        let sos = data.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        let start = sos + 2 + be16(&data, sos + 2);
        for b in &mut data[start..start + 6] {
            *b = 0x5A;
        }
        let image = decode(&data).unwrap();
        // The bottom rows come from the last intervals
        let bottom = 20 * 37 * 4;
        let worst = image.rgba[bottom..].iter().zip(&expected[bottom..]).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "{worst}");
        assert_ne!(image.rgba[..64], expected[..64]);
    }
}
