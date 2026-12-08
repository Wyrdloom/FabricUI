//! The glyph atlas: every rasterized glyph, packed into one RGBA texture the renderer uploads
//! as it changes.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

/// The glyph atlas: an RGBA bitmap with shelf packing. It doubles in size when full.
pub struct Atlas {
    /// Unique in the process: two atlases can have the same size and generation and hold
    /// different glyphs, so a renderer tells by this which one it last uploaded.
    id: u64,
    size: u32,
    pixels: Vec<u8>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    /// Area written since the last entry of `log`: x0, y0, x1, y1.
    dirty: Option<[u32; 4]>,
    /// Areas changed, oldest first, each with its change number (`changes` when it was closed).
    /// Each renderer remembers the number it last uploaded and takes the areas after it, so any
    /// number of renderers share the atlas. At most `LOG_MAX`: past that the two oldest are
    /// joined into one, still covering whatever changed after any number before them.
    log: VecDeque<(u64, [u32; 4])>,
    /// Entries ever put in `log`: the number of the latest.
    changes: u64,
    /// The change number `take_dirty` last gave out up to.
    taken: u64,
    /// Bumped when the atlas grows (the texture must be recreated).
    generation: u32,
    /// Times it was emptied (`reset`): places in it from before are drawn over.
    resets: u32,
}

const ATLAS_START: u32 = 512;
const ATLAS_MAX: u32 = 4096;
/// The most areas `Atlas::log` keeps apart.
const LOG_MAX: usize = 64;

/// The next `Atlas::id`.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Atlas {
    pub(crate) fn new() -> Atlas {
        // A single opaque texel at (0, 0) for solid fills that sample the atlas
        let mut pixels = vec![0u8; (ATLAS_START * ATLAS_START * 4) as usize];
        pixels[..4].copy_from_slice(&[255; 4]);
        Atlas { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), size: ATLAS_START, pixels, shelf_x: 2, shelf_y: 0, shelf_h: 2, dirty: Some([0, 0, ATLAS_START, ATLAS_START]), log: VecDeque::new(), changes: 0, taken: 0, generation: 0, resets: 0 }
    }

    /// Empties the atlas, keeping its size: every place in it is free again, and the renderer
    /// takes it whole (a new generation).
    pub(crate) fn reset(&mut self) {
        self.pixels.fill(0);
        self.pixels[..4].copy_from_slice(&[255; 4]);
        self.shelf_x = 2;
        self.shelf_y = 0;
        self.shelf_h = 2;
        self.generation += 1;
        self.resets += 1;
        self.dirty = Some([0, 0, self.size, self.size]);
    }

    /// Which atlas this is: no other in the process has the same id. A renderer that last
    /// uploaded another atlas (of another `Fonts`) takes this one whole.
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn size(&self) -> u32 {
        self.size
    }
    /// The atlas's texels, RGBA, row by row.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }
    /// How many times the atlas has been emptied to start again: a place in it (an image added
    /// with `Fonts::add_image`) is good while this stays the same. Growing keeps places.
    pub fn resets(&self) -> u32 {
        self.resets
    }
    /// The area changed since the last call (x0, y0, x1, y1), for one renderer of the atlas (or
    /// `take_update`). Another renderer keeps its own place with `changed_since`.
    pub fn take_dirty(&mut self) -> Option<[u32; 4]> {
        let (now, area) = self.changed_since(self.taken);
        self.taken = now;
        area
    }

    /// The area changed after change number `seen` (x0, y0, x1, y1), or None when nothing did,
    /// and the latest change number, which the caller remembers as what it has seen once it has
    /// the area. 0 is before anything was written: the atlas whole. Each renderer drawing from
    /// the atlas keeps its own number, so it gets every change whatever the others took.
    pub fn changed_since(&mut self, seen: u64) -> (u64, Option<[u32; 4]>) {
        if let Some(d) = self.dirty.take() {
            self.changes += 1;
            self.log.push_back((self.changes, d));
            if self.log.len() > LOG_MAX
                && let Some((_, oldest)) = self.log.pop_front()
                && let Some(next) = self.log.front_mut()
            {
                next.1 = union(oldest, next.1);
            }
        }
        let area = self.log.iter().filter(|(n, _)| *n > seen).map(|&(_, r)| r).reduce(union);
        (self.changes, area)
    }

    fn grow(&mut self) -> bool {
        if self.size >= ATLAS_MAX {
            return false;
        }
        let old = self.size;
        let new = old * 2;
        let mut pixels = vec![0u8; (new * new * 4) as usize];
        for y in 0..old {
            let src = (y * old * 4) as usize;
            let dst = (y * new * 4) as usize;
            pixels[dst..dst + old as usize * 4].copy_from_slice(&self.pixels[src..src + old as usize * 4]);
        }
        self.pixels = pixels;
        self.size = new;
        self.generation += 1;
        self.dirty = Some([0, 0, new, new]);
        true
    }

    /// Whether a w × h bitmap fits a shelf starting at (`x`, `y`) of an atlas `size` square (with
    /// a 1 px gap after it, and below it to the atlas's edge).
    fn fits(x: u32, y: u32, w: u32, h: u32, size: u32) -> bool {
        (x as u64 + w as u64) < size as u64 && (y as u64 + h as u64) < size as u64
    }

    /// Whether a w × h bitmap fits an empty atlas of the largest size: on the first shelf,
    /// beside the opaque texel at (0, 0), or the whole width of the next one, below it. One that
    /// doesn't can never be placed, so it mustn't empty or grow the atlas.
    pub(crate) fn can_hold(w: u32, h: u32) -> bool {
        Atlas::fits(2, 0, w, h, ATLAS_MAX) || Atlas::fits(0, 3, w, h, ATLAS_MAX)
    }

    /// Room for a w × h bitmap (with a 1 px gap), or None when the atlas can't grow further.
    pub(crate) fn allocate(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        if !Atlas::can_hold(w, h) {
            return None;
        }
        loop {
            // On this shelf, or a new one below it; a shelf is only left once the bitmap fits the
            // next, so an atlas that grows first can still use this one
            if Atlas::fits(self.shelf_x, self.shelf_y, w, h, self.size) {
                let at = [self.shelf_x, self.shelf_y];
                self.shelf_x += w + 1;
                self.shelf_h = self.shelf_h.max(h);
                return Some(at);
            }
            let next = self.shelf_y + self.shelf_h + 1;
            if Atlas::fits(0, next, w, h, self.size) {
                (self.shelf_x, self.shelf_y, self.shelf_h) = (w + 1, next, h);
                return Some([0, next]);
            }
            if !self.grow() {
                return None;
            }
        }
    }

    /// Writes a w × h RGBA bitmap at `at`.
    pub(crate) fn write(&mut self, at: [u32; 2], w: u32, h: u32, rgba: &[u8]) {
        for row in 0..h {
            let dst = (((at[1] + row) * self.size + at[0]) * 4) as usize;
            let src = (row * w * 4) as usize;
            self.pixels[dst..dst + w as usize * 4].copy_from_slice(&rgba[src..src + w as usize * 4]);
        }
        let r = [at[0], at[1], at[0] + w, at[1] + h];
        self.dirty = Some(self.dirty.map_or(r, |d| union(d, r)));
    }
}

/// The smallest area holding both `a` and `b` (x0, y0, x1, y1).
fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

impl crate::Fonts {
    /// An image of the app's own (an icon) put in the glyph atlas: `w` by `h` RGBA texels, row by
    /// row. Returns its place in atlas pixels (x0, y0, x1, y1), to draw as a glyph is (its alpha
    /// times a colour) while `Atlas::resets` stays the same. None when even an empty atlas can't
    /// hold it, which leaves the atlas as it was, or when a full one has no room for it this frame
    /// (`Fonts::atlas_full`: it starts again at the next frame, or, when it started again as
    /// this one began, stays as it is until it's tried again: `Fonts::retry_due`).
    pub fn add_image(&mut self, w: u32, h: u32, rgba: &[u8]) -> Option<[u32; 4]> {
        if w == 0 || h == 0 || !Atlas::can_hold(w, h) {
            return None;
        }
        let bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if rgba.len() < bytes {
            return None;
        }
        let at = self.make_room(w, h).ok()??;
        self.atlas.write(at, w, h, rgba);
        Some([at[0], at[1], at[0] + w, at[1] + h])
    }
}

/// Atlas changes for a renderer on another thread: the RGBA texels of `region` (row by row), and
/// the atlas (its id), size and generation they belong to (a new generation means a new, larger
/// atlas, sent whole). They bring a copy that had every change up to `since` up to `seen`.
///
/// Only the atlas makes them: read, never built elsewhere (an update sent to another process goes
/// as `to_bytes` and comes back with `from_bytes`), so fields can be added without breaking code
/// that uses it (`since` and `seen` were, 2026-12-03).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AtlasUpdate {
    pub atlas: u64,
    pub size: u32,
    pub generation: u32,
    pub region: [u32; 4],
    pub data: Vec<u8>,
    /// The change number a copy must have everything up to for this to bring it up to date
    /// (`Atlas::changed_since`); 0 when it is the atlas whole.
    pub since: u64,
    /// The change number a copy has everything up to once this is applied.
    pub seen: u64,
}

impl AtlasUpdate {
    /// Whether this is the atlas whole, which any copy can take, of this atlas or another.
    pub fn is_whole(&self) -> bool {
        self.region == [0, 0, self.size, self.size]
    }

    /// What a copy holds once this is applied (to it whole, or to a copy that had `since`).
    pub fn held(&self) -> AtlasHeld {
        AtlasHeld { atlas: self.atlas, size: self.size, generation: self.generation, seen: self.seen }
    }

    /// The update as bytes, for a renderer in another process (a remote screen): little-endian,
    /// the atlas (u64), size and generation (u32s), region (4 u32s), `since` and `seen` (u64s),
    /// then the texels with their length (u32) before them.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(52 + self.data.len());
        b.extend_from_slice(&self.atlas.to_le_bytes());
        for v in [self.size, self.generation, self.region[0], self.region[1], self.region[2], self.region[3]] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&self.since.to_le_bytes());
        b.extend_from_slice(&self.seen.to_le_bytes());
        b.extend_from_slice(&(self.data.len() as u32).to_le_bytes());
        b.extend_from_slice(&self.data);
        b
    }

    /// An update back from `to_bytes`'s bytes at the start of `bytes`, and how many it took; None
    /// when they're cut short, or the texels aren't the region's.
    pub fn from_bytes(bytes: &[u8]) -> Option<(AtlasUpdate, usize)> {
        let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default()));
        let u64_at = |at: usize| bytes.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
        let atlas = u64_at(0)?;
        let (size, generation) = (u32_at(8)?, u32_at(12)?);
        let region = [u32_at(16)?, u32_at(20)?, u32_at(24)?, u32_at(28)?];
        let (since, seen) = (u64_at(32)?, u64_at(40)?);
        let n = u32_at(48)? as usize;
        let data = bytes.get(52..52usize.checked_add(n)?)?.to_vec();
        // (Read from another computer: an atlas no bigger than one grows to, and a region inside it, or none)
        if size == 0 || size > ATLAS_MAX || region[2] > size || region[3] > size {
            return None;
        }
        let texels = (region[2].checked_sub(region[0])? as u64).checked_mul(region[3].checked_sub(region[1])? as u64)?.checked_mul(4)?;
        if data.len() as u64 != texels {
            return None;
        }
        Some((AtlasUpdate { atlas, size, generation, region, data, since, seen }, 52 + n))
    }
}

/// What a renderer's copy of an atlas holds: which atlas (its id), its size and generation, and
/// the change number it has every change up to. Each renderer has its own, so any number of them
/// share one atlas (see `Atlas::update_since`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AtlasHeld {
    pub atlas: u64,
    pub size: u32,
    pub generation: u32,
    pub seen: u64,
}

impl Atlas {
    /// The changes since the last call, copied out, for the one renderer that takes them all
    /// this way. A renderer made again, or one that was given another atlas meanwhile, doesn't
    /// get the atlas whole from this: use `update_since` with what that renderer holds.
    pub fn take_update(&mut self) -> Option<AtlasUpdate> {
        let since = self.taken;
        let r = self.take_dirty()?;
        Some(self.copy_out(r, since, self.taken))
    }

    /// What a renderer's copy that holds `held` (None: nothing yet) needs to have this atlas as it
    /// is, copied out (for a renderer on another thread), or None when it has it already. A copy
    /// of another atlas (another `Fonts`'s, or this one grown or started again) gets it whole, as
    /// `UiRenderer::prepare` uploads it; one of this atlas, whatever changed after its number.
    pub fn update_since(&mut self, held: Option<AtlasHeld>) -> Option<AtlasUpdate> {
        let key = (self.id, self.size, self.generation);
        match held {
            Some(h) if (h.atlas, h.size, h.generation) == key => {
                let (now, r) = self.changed_since(h.seen);
                Some(self.copy_out(r?, h.seen, now))
            }
            _ => {
                let (now, _) = self.changed_since(u64::MAX);
                Some(self.copy_out([0, 0, self.size, self.size], 0, now))
            }
        }
    }

    fn copy_out(&self, r: [u32; 4], since: u64, seen: u64) -> AtlasUpdate {
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in r[1]..r[3] {
            let s = ((y * self.size + r[0]) * 4) as usize;
            data.extend_from_slice(&self.pixels[s..s + w as usize * 4]);
        }
        AtlasUpdate { atlas: self.id, size: self.size, generation: self.generation, region: r, data, since, seen }
    }
}

#[cfg(test)]
mod tests {

    /// An update read from elsewhere is refused when its atlas has no size or one too big, or its region isn't inside
    /// it (it went to the GPU as it was, which failed), or its size overflows.
    #[test]
    fn an_update_read_from_elsewhere_is_inside_its_atlas() {
        let bytes = |size: u32, region: [u32; 4], data: &[u8]| AtlasUpdate { atlas: 1, size, generation: 0, region, data: data.to_vec(), since: 0, seen: 0 }.to_bytes();
        assert!(AtlasUpdate::from_bytes(&bytes(512, [0, 0, 1, 1], &[0; 4])).is_some());
        assert!(AtlasUpdate::from_bytes(&bytes(0, [0, 0, 0, 0], &[])).is_none(), "no size");
        assert!(AtlasUpdate::from_bytes(&bytes(ATLAS_MAX * 2, [0, 0, 0, 0], &[])).is_none(), "too big");
        assert!(AtlasUpdate::from_bytes(&bytes(1024, [5000, 5000, 5001, 5001], &[0; 4])).is_none(), "outside it");
        assert!(AtlasUpdate::from_bytes(&bytes(1024, [0, 0, u32::MAX, u32::MAX], &[])).is_none(), "overflowing");
    }

    use super::*;

    #[test]
    fn an_update_comes_back_from_its_bytes_and_damaged_bytes_are_none() {
        let mut a = Atlas::new();
        let whole = a.update_since(None).unwrap();
        let at = a.allocate(3, 2).unwrap();
        a.write(at, 3, 2, &[7; 24]);
        let part = a.update_since(Some(whole.held())).unwrap();
        for u in [&whole, &part] {
            let bytes = u.to_bytes();
            let (back, used) = AtlasUpdate::from_bytes(&bytes).unwrap();
            assert_eq!((back.to_bytes(), used), (bytes.clone(), bytes.len()));
            assert!(AtlasUpdate::from_bytes(&bytes[..bytes.len() - 1]).is_none());
        }
        // Texels that aren't the region's
        let mut wrong = part.to_bytes();
        wrong[16..20].copy_from_slice(&0u32.to_le_bytes());
        assert!(AtlasUpdate::from_bytes(&wrong).is_none());
    }

    #[test]
    fn atlas_grows_when_full() {
        let mut a = Atlas::new();
        let g0 = a.generation();
        for _ in 0..300 {
            a.allocate(40, 40).expect("room");
        }
        assert!(a.generation() > g0 && a.size() > ATLAS_START);
    }

    #[test]
    fn an_image_of_the_apps_own_is_written_into_the_atlas() {
        let mut f = crate::Fonts::new();
        let rgba: Vec<u8> = (0..3 * 2).flat_map(|i| [255, 255, 255, i as u8 * 40]).collect();
        let at = f.add_image(3, 2, &rgba).unwrap();
        assert_eq!((at[2] - at[0], at[3] - at[1]), (3, 2));
        let size = f.atlas().size();
        let texel = |x: u32, y: u32| f.atlas().pixels()[((y * size + x) * 4 + 3) as usize];
        assert_eq!((texel(at[0], at[1]), texel(at[0] + 2, at[1] + 1)), (0, 200));
        assert_eq!(f.add_image(0, 2, &rgba), None, "nothing to add");
        assert_eq!(f.add_image(9, 9, &rgba), None, "too few texels");
        assert_eq!(f.atlas().resets(), 0);
    }

    #[test]
    fn an_image_too_large_for_any_atlas_is_refused_and_keeps_what_is_there() {
        let mut f = crate::Fonts::new();
        let icon = [255u8; 4 * 4 * 4];
        let at = f.add_image(4, 4, &icon).unwrap();
        let (size, generation) = (f.atlas().size(), f.atlas().generation());
        // Dimensions whose byte count overflows u32, and ones that fit u32 but no atlas
        assert_eq!(f.add_image(u32::MAX, u32::MAX, &icon), None);
        assert_eq!(f.add_image(65_536, 65_536, &icon), None);
        assert_eq!(f.add_image(ATLAS_MAX, 1, &[255; ATLAS_MAX as usize * 4]), None);
        assert_eq!(f.add_image(1, ATLAS_MAX, &[255; ATLAS_MAX as usize * 4]), None);
        assert_eq!(f.atlas().resets(), 0, "places already given out stay good");
        assert_eq!((f.atlas().size(), f.atlas().generation()), (size, generation), "nor did it grow");
        assert_eq!(f.add_image(4, 4, &icon).map(|b| b[0] > at[0] || b[1] > at[1]), Some(true));
        // The largest that fits an empty atlas is still placed
        let side = ATLAS_MAX - 4;
        assert!(f.add_image(side, 1, &vec![255; side as usize * 4]).is_some());
    }

    #[test]
    fn an_image_that_fits_either_place_in_an_empty_atlas_is_placed() {
        // Beside the opaque texel, on the first shelf: as wide as leaves a gap after it, and as
        // tall as the atlas less one
        assert!(Atlas::can_hold(ATLAS_MAX - 3, ATLAS_MAX - 1));
        assert!(!Atlas::can_hold(ATLAS_MAX - 2, ATLAS_MAX - 3), "too wide for the first shelf, too tall for the next");
        // The whole width of the next shelf, below the texel
        assert!(Atlas::can_hold(ATLAS_MAX - 1, ATLAS_MAX - 4));
        assert!(!Atlas::can_hold(ATLAS_MAX - 1, ATLAS_MAX - 3));
        assert!(!Atlas::can_hold(ATLAS_MAX, 1) && !Atlas::can_hold(1, ATLAS_MAX));
        for (w, h) in [(ATLAS_MAX - 3, 1), (ATLAS_MAX - 1, 1), (1, ATLAS_MAX - 1), (ATLAS_MAX - 3, ATLAS_MAX - 1), (ATLAS_MAX - 1, ATLAS_MAX - 4)] {
            let mut f = crate::Fonts::new();
            let rgba = vec![255; w as usize * h as usize * 4];
            let at = f.add_image(w, h, &rgba).unwrap_or_else(|| panic!("{w} x {h} fits"));
            assert!(at[2] <= f.atlas().size() && at[3] <= f.atlas().size(), "{w} x {h} inside the atlas");
            assert_eq!(&f.atlas().pixels()[..4], &[255; 4], "{w} x {h}: the opaque texel is kept");
            // Again: beside it, or, with no room this frame, once the atlas starts again at the next
            if f.add_image(w, h, &rgba).is_none() {
                assert!(f.atlas_full() && f.atlas().resets() == 0, "{w} x {h} again");
                f.begin_frame();
                assert!(f.add_image(w, h, &rgba).is_some(), "{w} x {h} next frame");
            }
        }
    }

    #[test]
    fn places_never_overlap_however_the_atlas_grows() {
        let mut a = Atlas::new();
        let mut placed: Vec<[u32; 4]> = Vec::new();
        for (w, h) in [(300, 10), (400, 20), (900, 5), (2000, 700), (50, 3000), (4000, 30), (10, 10)] {
            let at = a.allocate(w, h).expect("room");
            let r = [at[0], at[1], at[0] + w, at[1] + h];
            assert!(r[2] <= a.size() && r[3] <= a.size());
            assert!(r[0] >= 2 || r[1] >= 2, "clear of the opaque texel");
            for p in &placed {
                assert!(r[2] <= p[0] || p[2] <= r[0] || r[3] <= p[1] || p[3] <= r[1], "{r:?} overlaps {p:?}");
            }
            placed.push(r);
        }
    }

    #[test]
    fn every_atlas_has_its_own_id_and_keeps_it() {
        let (mut a, b) = (Atlas::new(), Atlas::new());
        assert_ne!(a.id(), b.id(), "same size and generation, but not the same atlas");
        assert_eq!((a.size(), a.generation()), (b.size(), b.generation()));
        let id = a.id();
        a.reset();
        for _ in 0..300 {
            a.allocate(40, 40).expect("room");
        }
        assert_eq!(a.id(), id, "emptied and grown, it is still the same atlas");
        assert_eq!(a.take_update().map(|u| u.atlas), Some(id));
    }

    #[test]
    fn an_image_with_no_room_leaves_the_places_given_this_frame_alone() {
        let mut f = crate::Fonts::new();
        f.begin_frame();
        let first = f.add_image(4, 4, &[255; 4 * 4 * 4]).unwrap();
        while f.atlas.allocate(512, 512).is_some() {}
        let big = vec![255; 600 * 600 * 4];
        assert_eq!(f.add_image(600, 600, &big), None);
        assert_eq!(f.atlas().resets(), 0, "the first image's place is still its own");
        assert_eq!(&f.atlas().pixels()[((first[1] * f.atlas().size() + first[0]) * 4) as usize..][..4], &[255; 4]);
        f.begin_frame();
        assert_eq!(f.atlas().resets(), 1);
        assert!(f.add_image(600, 600, &big).is_some());
    }

    #[test]
    fn every_renderer_of_an_atlas_gets_each_change_whichever_takes_it_first() {
        let mut a = Atlas::new();
        let whole = [0, 0, a.size(), a.size()];
        // Two renderers, each with the change number it has everything up to
        let (first, all) = a.changed_since(0);
        assert_eq!(all, Some(whole), "from nothing, the atlas whole");
        let mut seen = [first, first];
        let at = a.allocate(4, 4).unwrap();
        a.write(at, 4, 4, &[255; 4 * 4 * 4]);
        let glyph = [at[0], at[1], at[0] + 4, at[1] + 4];
        let (now, area) = a.changed_since(seen[0]);
        assert_eq!(area, Some(glyph));
        seen[0] = now;
        assert_eq!(a.changed_since(seen[0]), (now, None), "nothing since");
        // The other takes the same change after the first did
        let (now, area) = a.changed_since(seen[1]);
        assert_eq!(area, Some(glyph));
        seen[1] = now;
        // Another change, and the one-renderer `take_dirty` keeps its own place too
        let at2 = a.allocate(6, 2).unwrap();
        a.write(at2, 6, 2, &[255; 6 * 2 * 4]);
        let second = [at2[0], at2[1], at2[0] + 6, at2[1] + 2];
        assert_eq!(a.changed_since(seen[1]).1, Some(second));
        assert_eq!(a.take_dirty(), Some(whole), "take_dirty hadn't taken anything yet");
        assert_eq!(a.take_dirty(), None);
        assert_eq!(a.changed_since(seen[0]).1, Some(second), "the first still gets it, and only it");
        assert_eq!(a.changed_since(first).1, Some(union(glyph, second)), "one further behind, both");
    }

    #[test]
    fn a_renderer_far_behind_still_gets_everything_changed_since() {
        let mut a = Atlas::new();
        let (start, _) = a.changed_since(0);
        let mut places = Vec::new();
        // Far more changes than the log keeps apart, each taken by another renderer as it came
        for _ in 0..LOG_MAX * 3 {
            let at = a.allocate(3, 3).unwrap();
            a.write(at, 3, 3, &[255; 3 * 3 * 4]);
            places.push([at[0], at[1], at[0] + 3, at[1] + 3]);
            a.changed_since(u64::MAX);
        }
        assert!(a.log.len() <= LOG_MAX);
        let (_, area) = a.changed_since(start);
        let area = area.unwrap();
        for p in &places {
            assert!(area[0] <= p[0] && area[1] <= p[1] && area[2] >= p[2] && area[3] >= p[3], "{p:?} is in {area:?}");
        }
        assert_eq!(a.changed_since(0).1, Some([0, 0, a.size(), a.size()]), "and from nothing, still the atlas whole");
    }

    #[test]
    fn a_reset_atlas_is_empty_again_and_sent_whole() {
        let mut a = Atlas::new();
        let first = a.allocate(10, 10).unwrap();
        let g = a.generation();
        a.take_dirty();
        a.reset();
        assert_eq!(a.allocate(10, 10), Some(first), "the same place is free again");
        assert_eq!(a.resets(), 1);
        assert!(a.generation() > g);
        assert_eq!(a.take_dirty(), Some([0, 0, a.size(), a.size()]));
        assert_eq!(&a.pixels()[..4], &[255; 4], "the solid texel stays");
    }

    #[test]
    fn a_copy_of_nothing_or_of_another_atlas_is_sent_this_one_whole() {
        let mut a = Atlas::new();
        let whole = [0, 0, a.size(), a.size()];
        // The one-renderer `take_update` took everything, and a renderer made again since gets it all
        while a.take_update().is_some() {}
        let u = a.update_since(None).expect("the atlas whole");
        assert!(u.is_whole() && u.region == whole && u.since == 0);
        assert_eq!(u.data.len(), (a.size() * a.size() * 4) as usize);
        let held = u.held();
        assert!(a.update_since(Some(held)).is_none(), "nothing new");
        // A glyph: only its area, from where that copy was
        let at = a.allocate(4, 4).unwrap();
        a.write(at, 4, 4, &[255; 4 * 4 * 4]);
        let u = a.update_since(Some(held)).unwrap();
        assert_eq!((u.region, u.since), ([at[0], at[1], at[0] + 4, at[1] + 4], held.seen));
        assert!(u.seen > held.seen && !u.is_whole());
        // And `take_update` still gets it too
        assert_eq!(a.take_update().map(|u| u.region), Some(u.region));
        // A copy of another atlas of the same size and generation: this one whole
        let mut other = Atlas::new();
        let theirs = other.update_since(None).unwrap().held();
        assert_eq!((theirs.size, theirs.generation), (held.size, held.generation));
        assert!(a.update_since(Some(theirs)).unwrap().is_whole());
        // A copy of this atlas before it grew: whole again, at its new size
        let before = a.update_since(None).unwrap().held();
        for _ in 0..300 {
            a.allocate(40, 40).expect("room");
        }
        let u = a.update_since(Some(before)).unwrap();
        assert!(u.is_whole() && u.size > before.size);
    }
}
