//! The glyph atlas: every rasterized glyph, packed into one RGBA texture the renderer uploads
//! as it changes.

/// The glyph atlas: an RGBA bitmap with shelf packing. It doubles in size when full.
pub struct Atlas {
    size: u32,
    pixels: Vec<u8>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    /// Changed area since the renderer last uploaded: x0, y0, x1, y1.
    dirty: Option<[u32; 4]>,
    /// Bumped when the atlas grows (the texture must be recreated).
    generation: u32,
}

const ATLAS_START: u32 = 512;
const ATLAS_MAX: u32 = 4096;

impl Atlas {
    pub(crate) fn new() -> Atlas {
        // A single opaque texel at (0, 0) for solid fills that sample the atlas
        let mut pixels = vec![0u8; (ATLAS_START * ATLAS_START * 4) as usize];
        pixels[..4].copy_from_slice(&[255; 4]);
        Atlas { size: ATLAS_START, pixels, shelf_x: 2, shelf_y: 0, shelf_h: 2, dirty: Some([0, 0, ATLAS_START, ATLAS_START]), generation: 0 }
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
        self.dirty = Some([0, 0, self.size, self.size]);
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
    /// The area changed since the last call (x0, y0, x1, y1), clearing it.
    pub fn take_dirty(&mut self) -> Option<[u32; 4]> {
        self.dirty.take()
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

    /// Room for a w × h bitmap (with a 1 px gap), or None when the atlas can't grow further.
    pub(crate) fn allocate(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        loop {
            if self.shelf_x + w + 1 > self.size {
                self.shelf_y += self.shelf_h + 1;
                self.shelf_x = 0;
                self.shelf_h = 0;
            }
            if self.shelf_y + h < self.size && w < self.size {
                let at = [self.shelf_x, self.shelf_y];
                self.shelf_x += w + 1;
                self.shelf_h = self.shelf_h.max(h);
                return Some(at);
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
        self.dirty = Some(match self.dirty {
            Some(d) => [d[0].min(r[0]), d[1].min(r[1]), d[2].max(r[2]), d[3].max(r[3])],
            None => r,
        });
    }
}

/// Atlas changes for a renderer on another thread: the RGBA texels of `region` (row by row), and
/// the atlas size and generation they belong to (a new generation means a new, larger atlas,
/// sent whole).
#[derive(Clone, Debug)]
pub struct AtlasUpdate {
    pub size: u32,
    pub generation: u32,
    pub region: [u32; 4],
    pub data: Vec<u8>,
}

impl Atlas {
    /// The changes since the last call, copied out (for a renderer on another thread).
    pub fn take_update(&mut self) -> Option<AtlasUpdate> {
        let r = self.take_dirty()?;
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in r[1]..r[3] {
            let s = ((y * self.size + r[0]) * 4) as usize;
            data.extend_from_slice(&self.pixels[s..s + w as usize * 4]);
        }
        Some(AtlasUpdate { size: self.size, generation: self.generation, region: r, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_reset_atlas_is_empty_again_and_sent_whole() {
        let mut a = Atlas::new();
        let first = a.allocate(10, 10).unwrap();
        let g = a.generation();
        a.take_dirty();
        a.reset();
        assert_eq!(a.allocate(10, 10), Some(first), "the same place is free again");
        assert!(a.generation() > g);
        assert_eq!(a.take_dirty(), Some([0, 0, a.size(), a.size()]));
        assert_eq!(&a.pixels()[..4], &[255; 4], "the solid texel stays");
    }
}
