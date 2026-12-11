//! Drawing frames on the CPU: what `OffscreenRenderer` draws with the GPU, drawn by a software
//! rasterizer instead, with no device, driver or display. Tests use it (Fabric UI's own and an
//! app's), so they need nothing outside the program; it draws as the GPU's pipeline does (the
//! same quads, clip rects, glyph atlas and images, the shader's shapes and patterns, blended
//! premultiplied in sRGB values into an 8-bit image), though not to the exact pixel.
//!
//! ```ignore
//! let mut image = SoftwareRenderer::new([800, 600], ImageFormat::Rgba8);
//! let out = ctx.run(input, screen, |ui| { ui.button("Save"); });
//! let pixels = image.render(&mut ctx.fonts, &out, ctx.pixels_per_point(), Color::BLACK)?;
//! ```
//!
//! Its layers (`layer(i)`) do what `UiRenderer`'s do: textures of the app's own given as pixels
//! (`register_texture`), the glyph atlas from the fonts or as updates from another thread, shared
//! between layers (`share_atlas`).

use crate::context::{FrameOutput, ImageData, LoadedImages};
use crate::geom::Color;
use crate::offscreen::{FrameRenderer, ImageFormat, Layer, OffscreenError, target_layout};
use crate::paint::{DrawCmd, Quad, TextureId};
use crate::render::{Apply, AtlasKey, apply_update, drawn, image_fits, region_written, scissor, to_upload};
use crate::text::{AtlasHeld, AtlasUpdate, Fonts};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The largest side of a texture or image, in pixels, and the largest image read back, in bytes:
/// wgpu's default limits, which a GPU's device gives at least.
pub const MAX_SIDE: u32 = 8192;
pub const MAX_BUFFER: u64 = 256 << 20;

/// A glyph atlas held as pixels, which layers drawing from the same `Fonts` may share.
struct SoftAtlas {
    pixels: Vec<u8>,
    of: AtlasKey,
    seen: u64,
}

type SharedAtlas = Arc<Mutex<Option<SoftAtlas>>>;

/// One layer's renderer: `UiRenderer`'s part, on the CPU. It's `Send`, so it can be prepared on
/// another thread with `prepare_with_updates`.
pub struct SoftwareLayer {
    atlas: SharedAtlas,
    textures: HashMap<u32, Arc<ImageData>>,
    next_texture: u32,
    /// The images loaded with `Context::load_image` that are kept, as they were given.
    loaded: HashMap<u32, Arc<ImageData>>,
    max_side: u32,
    quads: Vec<Quad>,
    cmds: Vec<DrawCmd>,
    screen_px: [u32; 2],
    ppp: f32,
    atlas_size: f32,
}

impl SoftwareLayer {
    fn new(max_side: u32) -> SoftwareLayer {
        SoftwareLayer {
            atlas: Default::default(),
            textures: HashMap::new(),
            next_texture: 1,
            loaded: HashMap::new(),
            max_side,
            quads: Vec::new(),
            cmds: Vec::new(),
            screen_px: [1, 1],
            ppp: 1.0,
            atlas_size: 1.0,
        }
    }

    /// Makes an image of the app's own drawable with `ui.image(id, size)`, as
    /// `UiRenderer::register_texture` does a texture. Pixels are RGBA, sRGB values, straight
    /// alpha; an image that can't be its size draws nothing.
    pub fn register_texture(&mut self, image: ImageData) -> TextureId {
        let id = self.next_texture;
        self.next_texture += 1;
        self.update_texture(TextureId(id), image);
        TextureId(id)
    }

    /// Gives a registered texture new pixels.
    pub fn update_texture(&mut self, id: TextureId, image: ImageData) {
        if image_fits(&image, self.max_side) {
            self.textures.insert(id.0, Arc::new(image));
        } else {
            self.textures.remove(&id.0);
        }
    }

    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.remove(&id.0);
    }

    /// Takes a frame: its quads, the glyph atlas changes from `fonts` and the screen size.
    pub fn prepare(&mut self, fonts: &mut Fonts, out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        self.upload_atlas(fonts);
        self.prepare_frame(out, screen_px, ppp);
    }

    /// Like `prepare`, with the atlas as `updates` (see `UiRenderer::prepare_with_updates`).
    pub fn prepare_with_updates(&mut self, updates: &[AtlasUpdate], out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        self.apply_atlas_updates(updates);
        self.prepare_frame(out, screen_px, ppp);
    }

    /// Applies atlas `updates` without taking a frame (see `UiRenderer::apply_atlas_updates`).
    pub fn apply_atlas_updates(&mut self, updates: &[AtlasUpdate]) {
        let mut guard = self.atlas.lock().unwrap_or_else(|e| e.into_inner());
        for u in updates {
            // (An atlas larger than a texture is left out, as the GPU's renderer leaves it)
            if u.size == 0 || u.size > self.max_side {
                continue;
            }
            let key = AtlasKey { id: u.atlas, size: u.size, generation: u.generation };
            match apply_update(guard.as_ref().map(|a| (a.of, a.seen)), u) {
                Apply::Drop => {
                    *guard = None;
                    continue;
                }
                Apply::Write { create, seen } => {
                    if create {
                        *guard = Some(SoftAtlas { pixels: vec![0; key.size as usize * key.size as usize * 4], of: key, seen: 0 });
                    }
                    if let Some(a) = guard.as_mut() {
                        a.seen = seen;
                    }
                }
            }
            let Some(a) = guard.as_mut() else { continue };
            if let Some([w, _]) = region_written(u) {
                write_rows(&mut a.pixels, a.of.size, u.region, &u.data, w as usize * 4);
            }
        }
    }

    /// Draws with `with`'s glyph atlas from now on (see `UiRenderer::share_atlas`).
    pub fn share_atlas(&mut self, with: &SoftwareLayer) {
        self.atlas = Arc::clone(&with.atlas);
    }

    pub fn shares_atlas_with(&self, other: &SoftwareLayer) -> bool {
        Arc::ptr_eq(&self.atlas, &other.atlas)
    }

    /// What this layer's atlas holds (None: none yet), for `Atlas::update_since`.
    pub fn atlas_held(&self) -> Option<AtlasHeld> {
        self.atlas.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|a| AtlasHeld { atlas: a.of.id, size: a.of.size, generation: a.of.generation, seen: a.seen })
    }

    fn upload_atlas(&mut self, fonts: &mut Fonts) {
        let atlas = fonts.atlas_mut();
        let key = AtlasKey::of(atlas);
        let mut guard = self.atlas.lock().unwrap_or_else(|e| e.into_inner());
        let (seen, region) = to_upload(guard.as_ref().map(|a| (a.of, a.seen)), key, atlas);
        if guard.as_ref().map(|a| a.of) != Some(key) {
            *guard = Some(SoftAtlas { pixels: vec![0; key.size as usize * key.size as usize * 4], of: key, seen: 0 });
        }
        let Some(a) = guard.as_mut() else { return };
        a.seen = seen;
        if let Some(r) = region {
            let size = atlas.size() as usize;
            let (w, h) = (r[2].saturating_sub(r[0]) as usize, r[3].saturating_sub(r[1]) as usize);
            if w > 0 && h > 0 {
                let pixels = atlas.pixels();
                let mut data = Vec::with_capacity(w * h * 4);
                for y in r[1] as usize..r[3] as usize {
                    let s = (y * size + r[0] as usize) * 4;
                    data.extend_from_slice(&pixels[s..s + w * 4]);
                }
                write_rows(&mut a.pixels, a.of.size, r, &data, w * 4);
            }
        }
    }

    /// Keeps the images loaded since the last frame, and drops those freed (as `UiRenderer`
    /// uploads them): never under ids below `LOADED_IMAGE_IDS`, the app's own textures'.
    fn sync_images(&mut self, images: &LoadedImages) {
        let textures = &mut self.textures;
        self.loaded.retain(|id, _| {
            let kept = images.contains_key(id);
            if !kept {
                textures.remove(id);
            }
            kept
        });
        for (&id, image) in images.range(crate::context::LOADED_IMAGE_IDS..) {
            if self.loaded.get(&id).is_some_and(|had| Arc::ptr_eq(had, image)) {
                continue;
            }
            if image_fits(image, self.max_side) {
                self.textures.insert(id, image.clone());
            } else {
                self.textures.remove(&id);
            }
            self.loaded.insert(id, image.clone());
        }
    }

    fn prepare_frame(&mut self, out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        self.sync_images(&out.images);
        self.quads.clear();
        self.quads.extend_from_slice(&out.quads);
        self.cmds = out.cmds.clone();
        self.screen_px = screen_px;
        self.ppp = ppp;
        self.atlas_size = self.atlas.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(1, |a| a.of.size) as f32;
    }

    /// Draws the prepared frame into `canvas` (see `UiRenderer::paint`).
    fn paint(&self, canvas: &mut Canvas) {
        let bounds = [self.screen_px[0].min(canvas.width), self.screen_px[1].min(canvas.height)];
        // The viewport is the whole target; the frame's points span it at the size prepared for
        let screen = [self.screen_px[0] as f32 / self.ppp, self.screen_px[1] as f32 / self.ppp];
        let scale = [canvas.width as f32 / screen[0], canvas.height as f32 / screen[1]];
        let atlas = self.atlas.lock().unwrap_or_else(|e| e.into_inner());
        let blank = Sampled { width: 1, height: 1, rgba: &[0, 0, 0, 0] };
        for c in &self.cmds {
            let Some(clip) = scissor(c.clip, self.ppp, bounds) else { continue };
            let tex = if c.texture == TextureId::FONT {
                atlas.as_ref().map_or(blank, |a| Sampled { width: a.of.size, height: a.of.size, rgba: &a.pixels })
            } else {
                match self.textures.get(&c.texture.0) {
                    Some(t) => Sampled { width: t.width, height: t.height, rgba: &t.rgba },
                    None => continue,
                }
            };
            let Some(range) = drawn(&c.quads, self.quads.len() as u32) else { continue };
            let u = Uniforms { atlas: self.atlas_size, ppp: self.ppp };
            for q in &self.quads[range.start as usize..range.end as usize] {
                draw_quad(canvas, q, tex, scale, clip, u);
            }
        }
    }
}

/// Draws frames into an image in memory on the CPU (see the module's documentation): what
/// `OffscreenRenderer` does, with the same API and image (`ImageFormat`), for tests and machines
/// with no GPU.
pub struct SoftwareRenderer {
    format: ImageFormat,
    size: [u32; 2],
    max_side: u32,
    max_buffer: u64,
    layers: Vec<SoftwareLayer>,
    canvas: Canvas,
    pixels: Vec<u8>,
}

impl SoftwareRenderer {
    /// A renderer drawing images `size_px` pixels in size (each side at least 1).
    pub fn new(size_px: [u32; 2], format: ImageFormat) -> SoftwareRenderer {
        SoftwareRenderer::with_limits(size_px, format, MAX_SIDE, MAX_BUFFER)
    }

    /// Like `new`, drawing textures and images up to `max_side` pixels a side and reading back
    /// images up to `max_buffer` bytes (rows padded as the GPU's are), as a device's limits do.
    pub fn with_limits(size_px: [u32; 2], format: ImageFormat, max_side: u32, max_buffer: u64) -> SoftwareRenderer {
        SoftwareRenderer { format, size: clamp_size(size_px), max_side, max_buffer, layers: Vec::new(), canvas: Canvas::default(), pixels: Vec::new() }
    }

    pub fn format(&self) -> ImageFormat {
        self.format
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn set_size(&mut self, size_px: [u32; 2]) {
        self.size = clamp_size(size_px);
    }

    /// The largest side of a texture or image it draws, in pixels.
    pub fn max_side(&self) -> u32 {
        self.max_side
    }

    /// The renderer for layer `i` (0 for `render`), to register textures for `ui.image` with.
    pub fn layer(&mut self, i: usize) -> &mut SoftwareLayer {
        while self.layers.len() <= i {
            self.layers.push(SoftwareLayer::new(self.max_side));
        }
        &mut self.layers[i]
    }

    /// Puts a new layer `i` in place of the one there (as a renderer made again is).
    pub fn replace_layer(&mut self, i: usize) -> &mut SoftwareLayer {
        self.layer(i);
        self.layers[i] = SoftwareLayer::new(self.max_side);
        &mut self.layers[i]
    }

    /// Draws a frame (see `OffscreenRenderer::render`).
    pub fn render(&mut self, fonts: &mut Fonts, output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        self.render_layers(&mut [Layer::new(fonts, output)], ppp, clear)
    }

    /// Draws several frames one over the other (see `OffscreenRenderer::render_layers`).
    pub fn render_layers(&mut self, layers: &mut [Layer<'_>], ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        let size = self.size;
        target_layout(size, self.max_side, self.max_buffer)?;
        if !layers.is_empty() {
            self.layer(layers.len() - 1);
        }
        for (layer, renderer) in layers.iter_mut().zip(self.layers.iter_mut()) {
            renderer.prepare(layer.fonts, layer.output, size, ppp);
        }
        self.paint_prepared(layers.len(), clear)
    }

    /// Draws a frame laid out elsewhere (see `OffscreenRenderer::render_with_updates`).
    pub fn render_with_updates(&mut self, updates: &[AtlasUpdate], output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        let size = self.size;
        target_layout(size, self.max_side, self.max_buffer)?;
        self.layer(0).prepare_with_updates(updates, output, size, ppp);
        self.paint_prepared(1, clear)
    }

    /// Draws the first `count` layers as they were last prepared over `clear`, and returns the
    /// image (see `OffscreenRenderer::paint_prepared`).
    pub fn paint_prepared(&mut self, count: usize, clear: Color) -> Result<&[u8], OffscreenError> {
        let size = self.size;
        target_layout(size, self.max_side, self.max_buffer)?;
        self.canvas.clear(size, premultiplied(clear));
        for layer in self.layers.iter().take(count) {
            layer.paint(&mut self.canvas);
        }
        self.pixels.clear();
        self.pixels.extend_from_slice(&self.canvas.rgba);
        if self.format == ImageFormat::Bgra8 {
            for p in self.pixels.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
        }
        Ok(&self.pixels)
    }
}

impl FrameRenderer for SoftwareRenderer {
    fn format(&self) -> ImageFormat {
        self.format
    }

    fn size(&self) -> [u32; 2] {
        self.size
    }

    fn set_size(&mut self, size_px: [u32; 2]) {
        SoftwareRenderer::set_size(self, size_px);
    }

    fn max_side(&self) -> u32 {
        self.max_side
    }

    fn render_layers(&mut self, layers: &mut [Layer<'_>], ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        SoftwareRenderer::render_layers(self, layers, ppp, clear)
    }

    fn render_with_updates(&mut self, updates: &[AtlasUpdate], output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        SoftwareRenderer::render_with_updates(self, updates, output, ppp, clear)
    }
}

fn clamp_size(size: [u32; 2]) -> [u32; 2] {
    [size[0].max(1), size[1].max(1)]
}

/// Writes rows of `data` (`row_bytes` apart) into `region` of an atlas `size` pixels a side.
fn write_rows(pixels: &mut [u8], size: u32, region: [u32; 4], data: &[u8], row_bytes: usize) {
    let size = size as usize;
    let (x0, y0) = (region[0] as usize, region[1] as usize);
    let (x1, y1) = ((region[2] as usize).min(size), (region[3] as usize).min(size));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let w = (x1 - x0) * 4;
    for (row, y) in (y0..y1).enumerate() {
        let to = (y * size + x0) * 4;
        let from = row * row_bytes;
        pixels[to..to + w].copy_from_slice(&data[from..from + w]);
    }
}

/// A colour premultiplied by its alpha (as the GPU's clear is), as 0–1 values.
fn premultiplied(c: Color) -> [f32; 4] {
    let [r, g, b, a] = c.0;
    let a = a.clamp(0.0, 1.0);
    [r * a, g * a, b * a, a]
}

/// The image drawn into: RGBA, premultiplied, 8 bits a channel, as the GPU's `Rgba8Unorm`
/// target holds it.
#[derive(Default)]
struct Canvas {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Canvas {
    fn clear(&mut self, size: [u32; 2], color: [f32; 4]) {
        self.width = size[0];
        self.height = size[1];
        let px = color.map(unorm);
        self.rgba.clear();
        self.rgba.reserve(size[0] as usize * size[1] as usize * 4);
        for _ in 0..size[0] as usize * size[1] as usize {
            self.rgba.extend_from_slice(&px);
        }
    }

    /// Blends `c` (straight alpha, clamped as a unorm target clamps it) over the pixel at `x`,
    /// `y` as the pipeline's `ALPHA_BLENDING` does: colour by source alpha, alpha "over".
    fn blend(&mut self, x: u32, y: u32, c: [f32; 4]) {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let a = c[3].clamp(0.0, 1.0);
        let dst = &mut self.rgba[i..i + 4];
        for k in 0..3 {
            let d = f32::from(dst[k]) / 255.0;
            dst[k] = unorm(c[k].clamp(0.0, 1.0) * a + d * (1.0 - a));
        }
        let d = f32::from(dst[3]) / 255.0;
        dst[3] = unorm(a + d * (1.0 - a));
    }
}

/// A 0–1 value as an 8-bit unorm, rounded to the nearest as the GPU converts it.
fn unorm(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A texture to sample: RGBA, straight alpha.
#[derive(Copy, Clone)]
struct Sampled<'a> {
    width: u32,
    height: u32,
    rgba: &'a [u8],
}

impl Sampled<'_> {
    /// The texture at `uv` (0–1 across it), filtered linearly and clamped to its edges, as the
    /// pipeline's sampler does.
    fn sample(&self, uv: [f32; 2]) -> [f32; 4] {
        let (w, h) = (self.width as i64, self.height as i64);
        let x = uv[0] * self.width as f32 - 0.5;
        let y = uv[1] * self.height as f32 - 0.5;
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let (x0, y0) = (x.floor() as i64, y.floor() as i64);
        let texel = |tx: i64, ty: i64| -> [f32; 4] {
            let (tx, ty) = (tx.clamp(0, w - 1) as usize, ty.clamp(0, h - 1) as usize);
            let i = (ty * self.width as usize + tx) * 4;
            match self.rgba.get(i..i + 4) {
                Some(p) => [p[0], p[1], p[2], p[3]].map(|v| f32::from(v) / 255.0),
                None => [0.0; 4],
            }
        };
        let (a, b, c, d) = (texel(x0, y0), texel(x0 + 1, y0), texel(x0, y0 + 1), texel(x0 + 1, y0 + 1));
        std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * fx;
            let bottom = c[k] + (d[k] - c[k]) * fx;
            top + (bottom - top) * fy
        })
    }
}

/// The shader's uniforms that fragments read.
#[derive(Copy, Clone)]
struct Uniforms {
    atlas: f32,
    ppp: f32,
}

/// What a vertex hands its fragments (the shader's `VOut`), those interpolated.
#[derive(Copy, Clone)]
struct Varying {
    local: [f32; 2],
    uv: [f32; 2],
    t: [f32; 2],
}

/// What's the same for every fragment of a quad (the shader's flat values).
struct Flat<'a> {
    half_size: [f32; 2],
    color: [f32; 4],
    radius_border: [f32; 2],
    kind: u32,
    uv0: f32,
    uv4: [f32; 4],
    extra: u32,
    tex: Sampled<'a>,
    u: Uniforms,
}

fn mix2(a: [f32; 2], b: [f32; 2], t: [f32; 2]) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t[0], a[1] + (b[1] - a[1]) * t[1]]
}

/// Draws quad `q` as the pipeline does: two triangles from the vertex shader's corners, each
/// pixel inside them (and `clip`) shaded by the fragment shader and blended.
fn draw_quad(canvas: &mut Canvas, q: &Quad, tex: Sampled<'_>, scale: [f32; 2], clip: [u32; 4], u: Uniforms) {
    const CORNERS: [[f32; 2]; 6] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let (lo, hi) = ([q.rect[0], q.rect[1]], [q.rect[2], q.rect[3]]);
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    let vertex = |c: [f32; 2]| -> ([f32; 2], Varying) {
        let mut p = mix2(lo, hi, c);
        if (q.kind == 1 || q.kind == 8) && q.radius != 0.0 {
            let mid = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
            let (s, co) = q.radius.sin_cos();
            let d = [p[0] - mid[0], p[1] - mid[1]];
            p = [mid[0] + d[0] * co - d[1] * s, mid[1] + d[0] * s + d[1] * co];
        }
        if q.kind == 7 {
            let top = mix2(lo, hi, [c[0], c[0]]);
            let bottom = mix2([q.uv[2], q.uv[3]], [q.uv[0], q.uv[1]], [c[0], c[0]]);
            p = mix2(top, bottom, [c[1], c[1]]);
        }
        let px = [p[0] * scale[0], p[1] * scale[1]];
        let v = Varying { local: [(c[0] - 0.5) * size[0], (c[1] - 0.5) * size[1]], uv: mix2([q.uv[0], q.uv[1]], [q.uv[2], q.uv[3]], c), t: c };
        (px, v)
    };
    let flat = Flat {
        half_size: [size[0] * 0.5, size[1] * 0.5],
        color: q.color,
        radius_border: [q.radius, q.border],
        kind: q.kind,
        uv0: q.uv[0],
        uv4: q.uv,
        extra: q.extra,
        tex,
        u,
    };
    let v: Vec<_> = CORNERS.iter().map(|&c| vertex(c)).collect();
    for tri in [[0, 1, 2], [3, 4, 5]] {
        draw_triangle(canvas, [v[tri[0]], v[tri[1]], v[tri[2]]], &flat, clip);
    }
}

/// The edge function of `p` against the edge from `a` to `b` (positive on one side), worked out
/// the same way whichever way round the edge is given, so a pixel on an edge two triangles share
/// is on exactly one side of each.
fn edge(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f64 {
    let f = |a: [f32; 2], b: [f32; 2]| {
        let (a, b, p) = (a.map(f64::from), b.map(f64::from), p.map(f64::from));
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    if (a[0], a[1]) <= (b[0], b[1]) { f(a, b) } else { -f(b, a) }
}

/// Whether a pixel exactly on the edge from `a` to `b` is drawn: by one of the two triangles
/// sharing it (they go along it opposite ways), never both, as the GPU's fill rule has it.
fn owns_edge(a: [f32; 2], b: [f32; 2]) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    dy > 0.0 || (dy == 0.0 && dx < 0.0)
}

fn draw_triangle(canvas: &mut Canvas, mut v: [([f32; 2], Varying); 3], flat: &Flat<'_>, clip: [u32; 4]) {
    let mut area = edge(v[0].0, v[1].0, v[2].0);
    if area == 0.0 {
        return;
    }
    if area < 0.0 {
        v.swap(1, 2);
        area = -area;
    }
    let (p0, p1, p2) = (v[0].0, v[1].0, v[2].0);
    let min_x = p0[0].min(p1[0]).min(p2[0]).floor().max(clip[0] as f32) as u32;
    let min_y = p0[1].min(p1[1]).min(p2[1]).floor().max(clip[1] as f32) as u32;
    let max_x = (p0[0].max(p1[0]).max(p2[0]).ceil().max(0.0) as u32).min(clip[0] + clip[2]);
    let max_y = (p0[1].max(p1[1]).max(p2[1]).ceil().max(0.0) as u32).min(clip[1] + clip[3]);
    let edges = [(p1, p2), (p2, p0), (p0, p1)];
    // The varyings at a point (inside or not: affine across the triangle, as derivatives are)
    let at = |p: [f32; 2]| -> Varying {
        let w = edges.map(|(a, b)| (edge(a, b, p) / area) as f32);
        let mix = |f: fn(&Varying) -> [f32; 2]| -> [f32; 2] {
            let (a, b, c) = (f(&v[0].1), f(&v[1].1), f(&v[2].1));
            [a[0] * w[0] + b[0] * w[1] + c[0] * w[2], a[1] * w[0] + b[1] * w[1] + c[1] * w[2]]
        };
        Varying { local: mix(|v| v.local), uv: mix(|v| v.uv), t: mix(|v| v.t) }
    };
    for y in min_y..max_y {
        for x in min_x..max_x {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            let inside = edges.iter().all(|&(a, b)| {
                let w = edge(a, b, p);
                w > 0.0 || (w == 0.0 && owns_edge(a, b))
            });
            if !inside {
                continue;
            }
            let here = at(p);
            // fwidth, from the neighbouring pixels' values (only the triangle uses it)
            let neighbours = if flat.kind == 6 { Some((at([p[0] + 1.0, p[1]]), at([p[0], p[1] + 1.0]))) } else { None };
            let c = fragment(flat, &here, p, neighbours);
            canvas.blend(x, y, c);
        }
    }
}

fn length(v: [f32; 2]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

fn rounded_box(p: [f32; 2], half_size: [f32; 2], r: f32) -> f32 {
    let rr = r.min(half_size[0].min(half_size[1]));
    let q = [p[0].abs() - half_size[0] + rr, p[1].abs() - half_size[1] + rr];
    length([q[0].max(0.0), q[1].max(0.0)]) + q[0].max(q[1]).min(0.0) - rr
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    [5.0f32, 3.0, 1.0].map(|k| {
        let k = (k + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

fn box_alpha(f: &Flat<'_>, local: [f32; 2]) -> f32 {
    let d = rounded_box(local, f.half_size, f.radius_border[0]) * f.u.ppp;
    let mut a = (0.5 - d).clamp(0.0, 1.0);
    if f.radius_border[1] > 0.0 {
        a *= (0.5 + d + f.radius_border[1] * f.u.ppp).clamp(0.0, 1.0);
    }
    a
}

fn corner_box(p: [f32; 2], half_size: [f32; 2], radii: [f32; 4]) -> f32 {
    let r = if p[1] < 0.0 {
        if p[0] > 0.0 { radii[1] } else { radii[0] }
    } else if p[0] > 0.0 {
        radii[2]
    } else {
        radii[3]
    };
    let m = half_size[0].min(half_size[1]);
    if r >= 0.0 {
        return rounded_box(p, half_size, r.min(m));
    }
    let c = (-r).min(m);
    let q = [p[0].abs() - half_size[0], p[1].abs() - half_size[1]];
    let square = length([q[0].max(0.0), q[1].max(0.0)]) + q[0].max(q[1]).min(0.0);
    let cut = (p[0].abs() + p[1].abs() - (half_size[0] + half_size[1] - c)) * std::f32::consts::FRAC_1_SQRT_2;
    square.max(cut)
}

fn line_cov(d: f32, w: f32, ppp: f32) -> f32 {
    ((w * 0.5 - d) * ppp + 0.5).clamp(0.0, 1.0)
}

fn fill_cov(d: f32, ppp: f32) -> f32 {
    (0.5 - d * ppp).clamp(0.0, 1.0)
}

fn fract(v: f32) -> f32 {
    v - v.floor()
}

fn hash(p: [f32; 2]) -> f32 {
    fract((p[0] * 127.1 + p[1] * 311.7).sin() * 43758.547)
}

fn tile(p: [f32; 2], size: [f32; 2]) -> [f32; 2] {
    [p[0] - (p[0] / size[0]).floor() * size[0], p[1] - (p[1] / size[1]).floor() * size[1]]
}

fn seg(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let pa = [p[0] - a[0], p[1] - a[1]];
    let ba = [b[0] - a[0], b[1] - a[1]];
    let h = ((pa[0] * ba[0] + pa[1] * ba[1]) / (ba[0] * ba[0] + ba[1] * ba[1])).clamp(0.0, 1.0);
    length([pa[0] - ba[0] * h, pa[1] - ba[1] * h])
}

fn repeat_d(v: f32, period: f32) -> f32 {
    let m = v - (v / period).floor() * period;
    m.min(period - m)
}

fn hex_cell(p: [f32; 2], size: f32) -> [f32; 2] {
    let s = [1.0, 1.732_050_8];
    let uv = [p[0] / size, p[1] / size];
    let a = [uv[0] - (uv[0] / s[0]).floor() * s[0] - s[0] * 0.5, uv[1] - (uv[1] / s[1]).floor() * s[1] - s[1] * 0.5];
    let h = [uv[0] - s[0] * 0.5, uv[1] - s[1] * 0.5];
    let b = [h[0] - (h[0] / s[0]).floor() * s[0] - s[0] * 0.5, h[1] - (h[1] / s[1]).floor() * s[1] - s[1] * 0.5];
    if a[0] * a[0] + a[1] * a[1] < b[0] * b[0] + b[1] * b[1] { a } else { b }
}

fn hex_edge(gv: [f32; 2]) -> f32 {
    let g = [gv[0].abs(), gv[1].abs()];
    let n = [0.5f32, 0.866_025_4];
    0.5 - (g[0] * n[0] + g[1] * n[1]).max(g[0])
}

/// Turns `q` by `a` radians, as the shader's leaves, petals and confetti are.
fn turn(q: [f32; 2], a: f32) -> [f32; 2] {
    let (s, c) = a.sin_cos();
    [q[0] * c + q[1] * s, q[1] * c - q[0] * s]
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: [f32; 2], k: f32) -> [f32; 2] {
    [a[0] + k, a[1] + k]
}

/// The shader's `pattern`: how much of pattern `n` covers point `p` (in points), only the pieces
/// in colour `piece[0]` of `piece[1]` when `piece[1]` > 0.
fn pattern(n: u32, p: [f32; 2], ppp: f32, piece: [f32; 2]) -> f32 {
    let line = |d: f32, w: f32| line_cov(d, w, ppp);
    let fill = |d: f32| fill_cov(d, ppp);
    let tau = std::f32::consts::TAU;
    match n {
        0 => hash([(p[0] / 1.5).floor(), (p[1] / 1.5).floor()]) * 1.6,
        1 => line(repeat_d(p[0], 28.0).min(repeat_d(p[1], 28.0)), 1.0),
        2 => {
            let major = line(repeat_d(p[0], 96.0).min(repeat_d(p[1], 96.0)), 1.2) * 2.0;
            let minor = line(repeat_d(p[0], 24.0).min(repeat_d(p[1], 24.0)), 0.6);
            major.max(minor)
        }
        3 => fill(length(add(tile(p, [18.0, 18.0]), -9.0)) - 1.3) * 1.5,
        4 => {
            let q = tile(p, [14.0, 14.0]);
            fill(length(add(q, -3.5)).min(length(add(q, -10.5))) - 2.2) * 1.3
        }
        5 => {
            let g = hex_cell(p, 46.0);
            let mut d = hex_edge(g) * 46.0;
            for end in [[-0.5, -0.2887], [0.5, -0.2887], [0.0, 0.5774]] {
                d = d.min(seg(g, [0.0, 0.0], end) * 46.0);
            }
            line(d, 1.0)
        }
        6 => line(repeat_d(p[0] + p[1], 8.0) * std::f32::consts::FRAC_1_SQRT_2, 0.8) * 1.2,
        7 => line(repeat_d(p[0] + p[1], 28.0) * std::f32::consts::FRAC_1_SQRT_2, 6.0),
        8 => line((tile(p, [4.0, 4.0])[1] - 0.5).abs(), 1.0) * 1.4,
        9 => {
            let y = tile(p, [60.0, 20.0])[1] - 10.0 + 6.0 * (p[0] * tau / 60.0).sin();
            line(y.abs(), 1.2) * 1.5
        }
        10 => {
            let y = tile(p, [160.0, 24.0])[1] - 12.0 + 4.0 * (p[0] * tau / 160.0 + (p[1] / 24.0).floor()).sin();
            line(y.abs(), 1.0) * 1.3
        }
        11 => {
            let row = (p[1] / 11.0).floor();
            let y = tile(p, [200.0, 11.0])[1] - 5.5 + 2.0 * (p[0] * tau / 200.0 + row * 1.7).sin();
            line(y.abs(), 0.8) * 1.3
        }
        12 => {
            let q = sub(tile(p, [160.0, 160.0]), [80.0, 74.0]);
            let wobble = 4.0 * (q[1].atan2(q[0]) * 3.0).sin();
            let l = length(q);
            line((l - 44.0 - wobble).abs().min((l - 26.0 - wobble * 0.6).abs()), 1.0) * 1.3
        }
        13 => {
            let q = tile(p, [80.0, 80.0]);
            let segments = [
                ([0.0, 20.0], [24.0, 20.0]),
                ([24.0, 20.0], [36.0, 32.0]),
                ([36.0, 32.0], [66.0, 32.0]),
                ([66.0, 32.0], [78.0, 20.0]),
                ([78.0, 20.0], [80.0, 20.0]),
                ([0.0, 70.0], [40.0, 70.0]),
                ([40.0, 70.0], [50.0, 60.0]),
                ([50.0, 60.0], [70.0, 60.0]),
                ([70.0, 60.0], [80.0, 70.0]),
                ([56.0, 32.0], [56.0, 45.5]),
                ([20.0, 70.0], [20.0, 56.5]),
            ];
            let mut d = f32::MAX;
            for (a, b) in segments {
                d = d.min(seg(q, a, b));
            }
            d = d.min((length(sub(q, [56.0, 48.0])) - 2.5).abs());
            d = d.min((length(sub(q, [20.0, 54.0])) - 2.5).abs());
            line(d, 1.2) * 1.4
        }
        14 => {
            let cell = [(p[0] / 30.0).floor(), (p[1] / 30.0).floor()];
            if hash(cell) > 0.35 {
                return 0.0;
            }
            let at = [hash(add(cell, 7.1)) * 24.0 + 3.0, hash(add(cell, 3.3)) * 24.0 + 3.0];
            fill(length(sub(tile(p, [30.0, 30.0]), at)) - (0.5 + 0.7 * hash(add(cell, 1.9)))) * 5.0
        }
        15 => {
            let cell = [(p[0] / 40.0).floor(), (p[1] / 40.0).floor()];
            if hash(cell) > 0.5 {
                return 0.0;
            }
            let r = 3.0 + 7.0 * hash(add(cell, 2.3));
            let at = [hash(add(cell, 5.7)) * (38.0 - 2.0 * r) + r + 1.0, hash(add(cell, 9.1)) * (38.0 - 2.0 * r) + r + 1.0];
            line((length(sub(tile(p, [40.0, 40.0]), at)) - r).abs(), 1.0) * 1.6
        }
        16 | 17 => {
            let size = if n == 17 { 50.0 } else { 45.0 };
            let cell = [(p[0] / size).floor(), (p[1] / size).floor()];
            if hash(cell) > 0.55 {
                return 0.0;
            }
            let a = hash(add(cell, 4.4)) * tau;
            let q = turn(add(tile(p, [size, size]), -size * 0.5), a);
            if n == 16 {
                let d = (length(sub(q, [0.0, 7.0])) - 11.0).max(length([q[0], q[1] + 7.0]) - 11.0);
                return fill(d) * 1.1;
            }
            let d = (length([q[0] / 7.0, q[1] / 3.5]) - 1.0) * 3.5;
            fill(d) * 1.1
        }
        18 => {
            let cell = [(p[0] / 40.0).floor(), (p[1] / 40.0).floor()];
            let h = hash(cell);
            if h > 0.45 {
                return 0.0;
            }
            if piece[1] > 0.0 && (hash(add(cell, 5.5)) * piece[1]).floor() != piece[0] {
                return 0.0;
            }
            let q = add(tile(p, [40.0, 40.0]), -20.0);
            if h < 0.15 {
                return fill(length(q) - 2.5) * 5.0;
            }
            let q = turn(q, hash(add(cell, 2.2)) * std::f32::consts::PI);
            let b = [q[0].abs() - 4.0, q[1].abs() - 1.5];
            fill(b[0].max(b[1])) * 5.0
        }
        19 => {
            let cell = [(p[0] / 40.0).floor(), (p[1] / 60.0).floor()];
            let q = tile(p, [40.0, 60.0]);
            let o = [hash(cell) * 20.0, hash(add(cell, 3.0)) * 30.0];
            let d = seg(q, [o[0] + 8.0, o[1] + 4.0], [o[0] + 4.0, o[1] + 16.0]).min(seg(q, [28.0, 26.0], [24.0, 38.0]));
            line(d, 1.0) * 1.6
        }
        20 => {
            let cell = [(p[0] / 70.0).floor(), (p[1] / 70.0).floor()];
            if hash(cell) > 0.6 {
                return 0.0;
            }
            let r = 5.0 + 17.0 * hash(add(cell, 1.3));
            let at = [hash(add(cell, 6.1)) * (68.0 - 2.0 * r) + r + 1.0, hash(add(cell, 8.7)) * (68.0 - 2.0 * r) + r + 1.0];
            line((length(sub(tile(p, [70.0, 70.0]), at)) - r).abs(), 1.0) * 1.5
        }
        21 => {
            let cell = [(p[0] / 80.0).floor(), (p[1] / 80.0).floor()];
            if hash(cell) > 0.4 {
                return 0.0;
            }
            let q = tile(p, [80.0, 80.0]);
            let o = [10.0 + hash(add(cell, 2.0)) * 30.0, 40.0 + hash(add(cell, 5.0)) * 30.0];
            line(seg(q, o, [o[0] + 30.0, o[1] - 18.0]), 1.0) * 1.5
        }
        22 => {
            let q = tile(p, [40.0, 40.0]);
            let q = [(q[0] - 20.0).abs(), (q[1] - 20.0).abs()];
            line((q[0] + q[1] - 18.0).abs() * std::f32::consts::FRAC_1_SQRT_2, 1.0) * 1.2
        }
        23 => line(hex_edge(hex_cell(p, 42.0)) * 42.0, 1.0),
        24 => line((tile(p, [32.0, 32.0])[1] - 31.5).abs(), 1.0) * 1.6,
        25 => {
            let q = tile(p, [56.0, 48.0]);
            let d = seg(q, [0.0, 48.0], [28.0, 0.0]).min(seg(q, [28.0, 0.0], [56.0, 48.0])).min((q[1] - 48.0).abs()).min(q[1]);
            line(d, 1.0)
        }
        _ => 0.0,
    }
}

/// The shader's `blurred_pattern`: `pattern` averaged round `p` as a Gaussian of standard
/// deviation `sigma` points weights it.
fn blurred_pattern(n: u32, p: [f32; 2], ppp: f32, sigma: f32, piece: [f32; 2]) -> f32 {
    if sigma <= 0.0 {
        return pattern(n, p, ppp, piece).clamp(0.0, 1.0);
    }
    let reach = sigma * 2.5;
    let (mut sum, mut weights) = (0.0, 0.0);
    for i in 0..24 {
        let r = ((i as f32 + 0.5) / 24.0).sqrt() * reach;
        let (s, c) = (i as f32 * 2.399_963_2).sin_cos();
        let w = (-(r * r) / (2.0 * sigma * sigma)).exp();
        sum += pattern(n, [p[0] + c * r, p[1] + s * r], ppp, piece).clamp(0.0, 1.0) * w;
        weights += w;
    }
    sum / weights
}

/// The shader's `gradient_at`: how far across a gradient at `degrees` point `local` is.
fn gradient_at(local: [f32; 2], half_size: [f32; 2], degrees: f32) -> f32 {
    let (s, c) = degrees.to_radians().sin_cos();
    let span = (2.0 * half_size[0] * s).abs() + (2.0 * half_size[1] * c).abs();
    ((local[0] * s - local[1] * c) / span.max(1e-4) + 0.5).clamp(0.0, 1.0)
}

/// The triangle's edge value at `t` (inside when positive), for kind 6.
fn triangle_edge(t: [f32; 2], dir: u32) -> f32 {
    let t = match dir {
        1 => [t[1], t[0]],
        2 => [1.0 - t[0], t[1]],
        3 => [1.0 - t[1], t[0]],
        _ => t,
    };
    (1.0 - 2.0 * (t[1] - 0.5).abs()) - t[0]
}

/// The shader's `fs_main`: the colour (straight alpha) of the fragment at pixel centre `pos`.
fn fragment(f: &Flat<'_>, v: &Varying, pos: [f32; 2], neighbours: Option<(Varying, Varying)>) -> [f32; 4] {
    let mut c = f.color;
    let ppp = f.u.ppp;
    match f.kind {
        1 => {
            let lum = c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722;
            let cov = f.tex.sample([v.uv[0] / f.u.atlas, v.uv[1] / f.u.atlas])[3];
            let k = 0.6 + 0.4 * (lum * 2.0).clamp(0.0, 1.0);
            c[3] *= cov.powf(k);
        }
        8 => {
            let t = f.tex.sample([v.uv[0] / f.u.atlas, v.uv[1] / f.u.atlas]);
            c = [t[0], t[1], t[2], t[3] * c[3]];
        }
        2 => {
            let [r, g, b] = hsv(f.color[0], v.t[0], 1.0 - v.t[1]);
            c = [r, g, b, box_alpha(f, v.local)];
        }
        3 => {
            let [r, g, b] = hsv(v.t[1], 1.0, 1.0);
            c = [r, g, b, box_alpha(f, v.local)];
        }
        4 => {
            let t = f.tex.sample(v.uv);
            c = std::array::from_fn(|k| c[k] * t[k]);
            c[3] *= box_alpha(f, v.local);
        }
        5 => {
            let cell = [(v.local[0] / 6.0).floor(), (v.local[1] / 6.0).floor()];
            let odd = ((cell[0] as i32).wrapping_add(cell[1] as i32)) & 1;
            let g = if odd == 1 { 0.5 } else { 0.75 };
            c = [g, g, g, box_alpha(f, v.local)];
        }
        6 => {
            let dir = f.uv0.round_ties_even() as u32;
            let e = triangle_edge(v.t, dir);
            let w = match neighbours {
                Some((right, below)) => (triangle_edge(right.t, dir) - e).abs() + (triangle_edge(below.t, dir) - e).abs(),
                None => 0.0,
            }
            .max(1e-4);
            c[3] *= (e / w + 0.5).clamp(0.0, 1.0);
        }
        7 => {}
        9 | 10 => {
            let d = corner_box(v.local, f.half_size, f.uv4) * ppp;
            let mut a = (0.5 - d).clamp(0.0, 1.0);
            let w = f.radius_border[1];
            if w > 0.0 {
                a *= (0.5 + d + w * ppp).clamp(0.0, 1.0);
                if f.kind == 10 {
                    let edge = [f.half_size[0] - v.local[0].abs(), f.half_size[1] - v.local[1].abs()];
                    let along = if edge[1] < edge[0] { v.local[0] } else { v.local[1] };
                    a *= if (along + 1000.0) % 9.0 < 5.0 { 1.0 } else { 0.0 };
                }
            }
            c[3] *= a;
        }
        11 => {
            let blur = f.radius_border[1].max(0.5);
            let d = rounded_box(v.local, [f.half_size[0] - blur, f.half_size[1] - blur], f.radius_border[0]);
            c[3] *= (0.5 - d / (2.0 * blur)).clamp(0.0, 1.0);
        }
        12 => {
            let n = f.uv0.round_ties_even() as u32;
            c[3] *= blurred_pattern(n, [pos[0] / ppp, pos[1] / ppp], ppp, f.uv4[1], [f.uv4[2], f.uv4[3]]) * box_alpha(f, v.local);
        }
        13 => {
            let e = crate::paint::unpack_rgba8(f.extra).0;
            let t = gradient_at(v.local, f.half_size, f.radius_border[0]);
            let a = c[3] + (e[3] - c[3]) * t;
            let rgb: [f32; 3] = std::array::from_fn(|k| (c[k] * c[3] + (e[k] * e[3] - c[k] * c[3]) * t) / a.max(1e-5));
            let d = corner_box(v.local, f.half_size, f.uv4) * ppp;
            c = [rgb[0], rgb[1], rgb[2], a * (0.5 - d).clamp(0.0, 1.0)];
        }
        14 => {
            let p = [pos[0] / ppp - f.uv4[0], pos[1] / ppp - f.uv4[1]];
            let d = length([p[0] / f.uv4[2].max(1e-4), p[1] / f.uv4[3].max(1e-4)]);
            c[3] *= (1.0 - d).clamp(0.0, 1.0) * box_alpha(f, v.local);
        }
        _ => c[3] *= box_alpha(f, v.local),
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Context;
    use crate::geom::{Rect, vec2};
    use crate::input::UiInput;

    fn at(pixels: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * w + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    }

    /// An atlas update made by hand, larger than any texture is, is left out as the GPU's renderer
    /// leaves it out: its pixels were asked for all the same, and counting them overflowed.
    #[test]
    fn an_atlas_update_larger_than_a_texture_is_left_out() {
        let mut image = SoftwareRenderer::new([4, 4], ImageFormat::Rgba8);
        let whole = crate::text::test_fonts().atlas_mut().update_since(None).unwrap();
        for size in [u32::MAX, MAX_SIDE + 1, 0] {
            let mut update = whole.clone();
            (update.size, update.region, update.data) = (size, [0, 0, size, size], Vec::new());
            image.layer(0).apply_atlas_updates(&[update]);
            assert_eq!(image.layer(0).atlas_held(), None, "{size}");
        }
    }

    #[test]
    fn a_rectangle_fills_its_pixels_and_nothing_else() {
        let mut image = SoftwareRenderer::new([20, 20], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(20.0, 20.0));
        let out = ctx.run(UiInput::default(), screen, |ui| ui.paint_rect(Rect::from_min_size(vec2(5.0, 5.0), vec2(10.0, 10.0)), Color::rgb(1.0, 0.0, 0.0), 0.0));
        let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
        assert_eq!(at(pixels, 20, 10, 10), [255, 0, 0, 255]);
        assert_eq!(at(pixels, 20, 2, 2), [0, 0, 0, 255]);
        // Every pixel inside drawn once: a half-transparent one blends the same everywhere,
        // the diagonal the two triangles share included
        let out = ctx.run(UiInput::default(), screen, |ui| ui.paint_rect(screen, Color::rgb(1.0, 1.0, 1.0).alpha(0.5), 0.0));
        let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
        assert!(pixels.chunks(4).all(|p| p == [128, 128, 128, 255]), "drawn once each");
    }

    #[test]
    fn a_clip_rect_keeps_drawing_inside_it() {
        let mut image = SoftwareRenderer::new([20, 20], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(20.0, 20.0));
        let out = ctx.run(UiInput::default(), screen, |ui| {
            let mut left = ui.child_ui_clipped(Rect::from_min_size(vec2(0.0, 0.0), vec2(10.0, 20.0)), crate::ui::Direction::Vertical);
            left.paint_rect(screen, Color::rgb(0.0, 1.0, 0.0), 0.0);
        });
        let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
        assert_eq!(at(pixels, 20, 5, 10)[1], 255);
        assert_eq!(at(pixels, 20, 15, 10)[1], 0);
    }

    #[test]
    fn textures_are_sampled_linearly_and_clamped_to_their_edges() {
        let t = Sampled { width: 2, height: 1, rgba: &[0, 0, 0, 255, 255, 255, 255, 255] };
        assert_eq!(t.sample([0.25, 0.5])[0], 0.0, "a texel's centre is its own value");
        assert_eq!(t.sample([0.5, 0.5])[0], 0.5, "halfway between two texels");
        assert_eq!(t.sample([-1.0, 0.5])[0], 0.0, "past the edge, the edge");
        assert_eq!(t.sample([2.0, 0.5])[0], 1.0);
    }

    #[test]
    fn bgra_images_have_red_and_blue_swapped() {
        let mut image = SoftwareRenderer::new([4, 4], ImageFormat::Bgra8);
        let mut ctx = Context::new();
        let out = ctx.run(UiInput::default(), Rect::from_min_size(vec2(0.0, 0.0), vec2(4.0, 4.0)), |_| {});
        let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::rgb(1.0, 0.0, 0.0)).unwrap();
        assert_eq!(at(pixels, 4, 1, 1), [0, 0, 255, 255]);
    }

    /// Points across a stretch of the page, every two points.
    fn points() -> impl Iterator<Item = [f32; 2]> {
        (0..200).flat_map(|y| (0..200).map(move |x| [x as f32 * 2.0 + 0.25, y as f32 * 2.0 + 0.25]))
    }

    #[test]
    fn each_piece_of_confetti_is_drawn_in_exactly_one_of_its_colours() {
        let confetti = crate::look::Texture::Confetti.index();
        let mut drawn = 0;
        for p in points() {
            let whole = pattern(confetti, p, 1.0, [0.0, 0.0]);
            let shares: Vec<f32> = (0..4).map(|k| pattern(confetti, p, 1.0, [k as f32, 4.0])).collect();
            // In one colour only, the one that draws it whole
            assert!(shares.iter().filter(|&&v| v > 0.0).count() <= 1, "{p:?}");
            assert_eq!(shares.iter().sum::<f32>(), whole, "{p:?}");
            drawn += usize::from(whole > 0.0);
        }
        assert!(drawn > 0);
        // Every colour has its pieces
        for k in 0..4 {
            assert!(points().any(|p| pattern(confetti, p, 1.0, [k as f32, 4.0]) > 0.0), "colour {k}");
        }
    }

    #[test]
    fn a_blurred_pattern_spreads_its_lines_onto_the_page_beside_them() {
        let grid = crate::look::Texture::Grid.index();
        // On a line of the grid, and halfway between two
        let (on, off) = ([28.0, 14.0], [14.0, 14.0]);
        assert_eq!((blurred_pattern(grid, on, 1.0, 0.0, [0.0; 2]), blurred_pattern(grid, off, 1.0, 0.0, [0.0; 2])), (1.0, 0.0));
        let (on_blurred, off_blurred) = (blurred_pattern(grid, on, 1.0, 6.0, [0.0; 2]), blurred_pattern(grid, off, 1.0, 6.0, [0.0; 2]));
        assert!(on_blurred < 1.0 && on_blurred > off_blurred, "{on_blurred} {off_blurred}");
        assert!(off_blurred > 0.0, "the lines reach it");
    }

    #[test]
    fn a_gradient_runs_as_css_turns_it() {
        let half = [50.0, 20.0];
        // 135 degrees: from the top left corner to the bottom right
        assert_eq!(gradient_at([-50.0, -20.0], half, 135.0), 0.0);
        assert!((gradient_at([50.0, 20.0], half, 135.0) - 1.0).abs() < 1e-5);
        assert!((gradient_at([0.0, 0.0], half, 135.0) - 0.5).abs() < 1e-5);
        // 90: left to right; 0: bottom to top
        assert!(gradient_at([-50.0, 0.0], half, 90.0).abs() < 1e-5 && (gradient_at([50.0, 0.0], half, 90.0) - 1.0).abs() < 1e-5);
        assert!(gradient_at([0.0, 20.0], half, 0.0).abs() < 1e-5 && (gradient_at([0.0, -20.0], half, 0.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_layer_is_sent_to_another_thread() {
        fn send<T: Send>(_: &T) {}
        send(&SoftwareRenderer::new([1, 1], ImageFormat::Rgba8).layer(0));
    }
}
