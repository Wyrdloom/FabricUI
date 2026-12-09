//! Drawing frames without a window: into a texture that is read back as an image in memory, for
//! a toolkit that shows images itself (GTK, through cairo), for recording a UI frame by frame, and
//! for pictures of it.
//!
//! ```ignore
//! let mut image = OffscreenRenderer::headless([800, 600], ImageFormat::Rgba8)?;
//! let out = ctx.run(input, screen, |ui| { ui.button("Save"); });
//! let pixels = image.render(&mut ctx.fonts, &out, ctx.pixels_per_point(), Color::BLACK)?;
//! ```
//!
//! `FrameRenderer` is what both this and the CPU's `software::SoftwareRenderer` do: tests draw
//! with the software one, which needs no GPU, and an app takes either.

use crate::context::FrameOutput;
use crate::geom::Color;
use crate::render::UiRenderer;
use crate::text::Fonts;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Poll, Wake, Waker};

/// How an image's pixels are laid out: four bytes each, rows top to bottom, no padding between
/// rows. Either way colours are in sRGB, as the theme's colours are, and premultiplied by alpha
/// (as cairo wants them). Over an opaque clear colour every pixel is opaque, so that makes no
/// difference; for straight alpha over a transparent one, divide the colours by alpha.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    /// Red, green, blue, alpha: for image files and video encoders.
    Rgba8,
    /// Blue, green, red, alpha: cairo's `ARGB32` (and Windows' DIBs) on little-endian machines,
    /// which is every machine wgpu runs on.
    Bgra8,
}

impl ImageFormat {
    /// The texture format drawn into. Not an sRGB one, so colours blend in sRGB values, as a
    /// browser blends them (blending in linear light made faint lines and see-through panels
    /// look about three times brighter, 2026-12-05).
    pub fn texture_format(self) -> wgpu::TextureFormat {
        match self {
            ImageFormat::Rgba8 => wgpu::TextureFormat::Rgba8Unorm,
            ImageFormat::Bgra8 => wgpu::TextureFormat::Bgra8Unorm,
        }
    }
}

/// Why drawing without a window failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OffscreenError {
    /// No GPU adapter (no GPU, or no driver wgpu can use): there is nothing to draw with.
    NoAdapter(String),
    /// The adapter wouldn't give a device.
    NoDevice(String),
    /// The GPU didn't finish the frame (the device was lost, say).
    Poll(String),
    /// The image couldn't be read back.
    Readback,
    /// The image is larger than the device can draw or read back: `size` pixels, where its
    /// textures go up to `max_side` pixels a side and its buffers to `max_buffer` bytes.
    TooLarge { size: [u32; 2], max_side: u32, max_buffer: u64 },
}

impl std::fmt::Display for OffscreenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OffscreenError::NoAdapter(e) => write!(f, "no GPU adapter: {e}"),
            OffscreenError::NoDevice(e) => write!(f, "no GPU device: {e}"),
            OffscreenError::Poll(e) => write!(f, "the GPU didn't finish the frame: {e}"),
            OffscreenError::Readback => write!(f, "the frame couldn't be read back from the GPU"),
            OffscreenError::TooLarge { size: [w, h], max_side, max_buffer } => {
                write!(f, "a {w} × {h} image is larger than the GPU draws ({max_side} pixels a side, {max_buffer} bytes to read back)")
            }
        }
    }
}

impl std::error::Error for OffscreenError {}

/// One frame to draw: its output and the fonts it was laid out with (whose glyph atlas it uses).
pub struct Layer<'a> {
    pub fonts: &'a mut Fonts,
    pub output: &'a FrameOutput,
}

impl<'a> Layer<'a> {
    pub fn new(fonts: &'a mut Fonts, output: &'a FrameOutput) -> Layer<'a> {
        Layer { fonts, output }
    }
}

/// What draws frames into an image in memory: the GPU (`OffscreenRenderer`) or the CPU
/// (`software::SoftwareRenderer`, which tests use, needing no GPU). Both give the same image
/// (`ImageFormat`) for the same frames, though not to the exact pixel.
pub trait FrameRenderer {
    fn format(&self) -> ImageFormat;
    /// The image's size in pixels.
    fn size(&self) -> [u32; 2];
    /// Sets the image's size in pixels (each at least 1).
    fn set_size(&mut self, size_px: [u32; 2]);
    /// The largest side of an image, or of a texture drawn into it, in pixels (the device's).
    fn max_side(&self) -> u32;
    /// Draws several frames one over the other in order over `clear` (see
    /// `OffscreenRenderer::render_layers`).
    fn render_layers(&mut self, layers: &mut [Layer<'_>], ppp: f32, clear: Color) -> Result<&[u8], OffscreenError>;
    /// Draws a frame laid out elsewhere, its glyph atlas as `updates` (see
    /// `OffscreenRenderer::render_with_updates`).
    fn render_with_updates(&mut self, updates: &[crate::text::AtlasUpdate], output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError>;
    /// Draws a frame laid out at `ppp` pixels per point over `clear`, and returns the image.
    fn render(&mut self, fonts: &mut Fonts, output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        self.render_layers(&mut [Layer::new(fonts, output)], ppp, clear)
    }
}

/// The texture drawn into and the buffer it's copied to, kept between frames of one size.
struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    buffer: wgpu::Buffer,
}

/// Draws frames into an image in memory. The texture and buffers are made once and kept while
/// the size stays the same, so a frame costs a draw and a copy (about 2 ms for a window's worth
/// of UI).
pub struct OffscreenRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: ImageFormat,
    size: [u32; 2],
    /// One per layer, since each holds its frame's quads and its fonts' atlas.
    renderers: Vec<UiRenderer>,
    target: Option<Target>,
    pixels: Vec<u8>,
}

impl OffscreenRenderer {
    /// A renderer drawing images `size_px` pixels in size with an app's own device.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, size_px: [u32; 2], format: ImageFormat) -> OffscreenRenderer {
        OffscreenRenderer { device: device.clone(), queue: queue.clone(), format, size: clamp_size(size_px), renderers: Vec::new(), target: None, pixels: Vec::new() }
    }

    /// A renderer with a device of its own, for a program with no window (pictures, recordings,
    /// tests). Fails where there is no GPU adapter.
    pub fn headless(size_px: [u32; 2], format: ImageFormat) -> Result<OffscreenRenderer, OffscreenError> {
        let (device, queue) = headless_device()?;
        Ok(OffscreenRenderer::new(&device, &queue, size_px, format))
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn format(&self) -> ImageFormat {
        self.format
    }

    /// The image's size in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Sets the image's size in pixels (each at least 1). The texture is made again on the next
    /// frame only when the size changed, so this can be called every frame.
    pub fn set_size(&mut self, size_px: [u32; 2]) {
        let size = clamp_size(size_px);
        if size != self.size {
            self.size = size;
            self.target = None;
        }
    }

    /// The renderer for layer `i` (0 for `render`), to register textures for `ui.image` with.
    pub fn renderer(&mut self, i: usize) -> &mut UiRenderer {
        while self.renderers.len() <= i {
            self.renderers.push(UiRenderer::new(&self.device, self.format.texture_format()));
        }
        &mut self.renderers[i]
    }

    /// Draws a frame laid out at `ppp` pixels per point over `clear`, and returns the image (see
    /// `ImageFormat`): `size()` pixels, rows `4 * width` bytes apart. It blocks until the GPU is done.
    /// A size larger than the device allows is `OffscreenError::TooLarge`, with nothing made.
    pub fn render(&mut self, fonts: &mut Fonts, output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        self.render_layers(&mut [Layer::new(fonts, output)], ppp, clear)
    }

    /// Like `render`, for several frames drawn one over the other in order (a UI, then a pointer
    /// drawn by a context of its own over it).
    pub fn render_layers(&mut self, layers: &mut [Layer<'_>], ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        let size = self.size;
        let limits = self.device.limits();
        target_layout(size, limits.max_texture_dimension_2d, limits.max_buffer_size)?;
        if !layers.is_empty() {
            self.renderer(layers.len() - 1);
        }
        for (layer, renderer) in layers.iter_mut().zip(self.renderers.iter_mut()) {
            renderer.prepare(&self.device, &self.queue, layer.fonts, layer.output, size, ppp);
        }
        self.paint_prepared(layers.len(), clear)
    }

    /// Like `render`, for a frame laid out elsewhere (a remote frame, `remote::FrameDecoder`): the
    /// glyph atlas comes as its `updates` (in order) rather than from fonts here.
    pub fn render_with_updates(&mut self, updates: &[crate::text::AtlasUpdate], output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        let size = self.size;
        let limits = self.device.limits();
        target_layout(size, limits.max_texture_dimension_2d, limits.max_buffer_size)?;
        self.renderer(0);
        self.renderers[0].prepare_with_updates(&self.device, &self.queue, updates, output, size, ppp);
        self.paint_prepared(1, clear)
    }

    /// Draws the first `count` renderers' frames as they were last prepared (each `renderer(i)`'s
    /// `prepare` or `prepare_with_updates`, for renderers given the atlas as updates) over
    /// `clear`, and returns the image.
    pub fn paint_prepared(&mut self, count: usize, clear: Color) -> Result<&[u8], OffscreenError> {
        let size = self.size;
        let limits = self.device.limits();
        let (stride, buffer_size) = target_layout(size, limits.max_texture_dimension_2d, limits.max_buffer_size)?;
        let target = self.target.get_or_insert_with(|| make_target(&self.device, size, stride, buffer_size, self.format.texture_format()));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FabricUI offscreen"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear_color(clear)), store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            for renderer in self.renderers.iter().take(count) {
                renderer.paint(&mut pass, size);
            }
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &target.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &target.buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(size[1]) } },
            wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let mapped = Arc::new(AtomicBool::new(false));
        target.buffer.slice(..).map_async(wgpu::MapMode::Read, {
            let mapped = mapped.clone();
            move |result| mapped.store(result.is_ok(), Ordering::Release)
        });
        let waited = self.device.poll(wgpu::PollType::wait_indefinitely());
        forget_on_failed_wait(&mut self.target, waited)?;
        let Some(target) = &self.target else { return Err(OffscreenError::Readback) };
        if !mapped.load(Ordering::Acquire) {
            // A failed map still leaves the buffer to unmap before it's used again
            target.buffer.unmap();
            return Err(OffscreenError::Readback);
        }
        // (A mapped range that can't be read is a failed read back too)
        let read = match target.buffer.slice(..).get_mapped_range() {
            Ok(data) => {
                unpad_rows(&data, stride as usize, size[0] as usize * 4, size[1] as usize, &mut self.pixels);
                true
            }
            Err(_) => false,
        };
        target.buffer.unmap();
        if !read {
            return Err(OffscreenError::Readback);
        }
        Ok(&self.pixels)
    }
}

impl FrameRenderer for OffscreenRenderer {
    fn format(&self) -> ImageFormat {
        self.format
    }

    fn size(&self) -> [u32; 2] {
        self.size
    }

    fn set_size(&mut self, size_px: [u32; 2]) {
        OffscreenRenderer::set_size(self, size_px);
    }

    fn max_side(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    fn render_layers(&mut self, layers: &mut [Layer<'_>], ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        OffscreenRenderer::render_layers(self, layers, ppp, clear)
    }

    fn render_with_updates(&mut self, updates: &[crate::text::AtlasUpdate], output: &FrameOutput, ppp: f32, clear: Color) -> Result<&[u8], OffscreenError> {
        OffscreenRenderer::render_with_updates(self, updates, output, ppp, clear)
    }
}

/// After waiting for the GPU: on a failed wait the target, its buffer's map still pending, is
/// dropped, so the next render makes a new one rather than mapping it again (which panics,
/// 2026-12-03).
fn forget_on_failed_wait<T, R, E: std::fmt::Display>(target: &mut Option<T>, waited: Result<R, E>) -> Result<(), OffscreenError> {
    if let Err(e) = waited {
        *target = None;
        return Err(OffscreenError::Poll(e.to_string()));
    }
    Ok(())
}

/// A device and queue on the default adapter, made without a window or an async runtime.
pub fn headless_device() -> Result<(wgpu::Device, wgpu::Queue), OffscreenError> {
    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| OffscreenError::NoAdapter(e.to_string()))?;
    block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("FabricUI offscreen"), ..Default::default() })).map_err(|e| OffscreenError::NoDevice(e.to_string()))
}

/// A texture can't be 0 pixels in either direction.
fn clamp_size(size: [u32; 2]) -> [u32; 2] {
    [size[0].max(1), size[1].max(1)]
}

/// The bytes between rows in a buffer a texture is copied to: wgpu wants a multiple of 256. None
/// when that doesn't fit a u32, as wgpu takes it.
fn padded_stride(width: u32) -> Option<u32> {
    width.checked_mul(4)?.checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// The readback buffer's stride and size for an image `size` pixels in size, or `TooLarge` when
/// a side is past `max_side` (the device's largest 2D texture) or the buffer past `max_buffer`
/// bytes, before anything is made: wgpu stops the program for a texture or buffer too large.
pub(crate) fn target_layout(size: [u32; 2], max_side: u32, max_buffer: u64) -> Result<(u32, u64), OffscreenError> {
    let too_large = OffscreenError::TooLarge { size, max_side, max_buffer };
    if size[0] > max_side || size[1] > max_side {
        return Err(too_large);
    }
    let stride = padded_stride(size[0]).ok_or(too_large.clone())?;
    // The pixels unpadded are kept in memory too, so they must fit a usize
    let bytes = (stride as u64).checked_mul(size[1] as u64).filter(|&b| b <= max_buffer && usize::try_from(b).is_ok()).ok_or(too_large)?;
    Ok((stride, bytes))
}

/// Copies `rows` rows of `row_bytes` each, `stride` apart in `from`, into `to` with no gaps.
fn unpad_rows(from: &[u8], stride: usize, row_bytes: usize, rows: usize, to: &mut Vec<u8>) {
    to.clear();
    to.reserve(row_bytes * rows);
    for y in 0..rows {
        to.extend_from_slice(&from[y * stride..y * stride + row_bytes]);
    }
}

/// The clear colour as the render pass wants it: premultiplied, so the image comes out
/// premultiplied as `ImageFormat` says (blending premultiplies what's drawn over it the same way).
fn clear_color(c: Color) -> wgpu::Color {
    let [r, g, b, a] = c.0;
    let a = a.clamp(0.0, 1.0) as f64;
    wgpu::Color { r: r as f64 * a, g: g as f64 * a, b: b as f64 * a, a }
}

fn make_target(device: &wgpu::Device, size: [u32; 2], stride: u32, buffer_size: u64, format: wgpu::TextureFormat) -> Target {
    debug_assert_eq!(Some(stride as u64 * size[1] as u64), Some(buffer_size));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("FabricUI offscreen"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("FabricUI readback"),
        size: buffer_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    Target { texture, view, buffer }
}

/// Wakes the thread waiting in `block_on`.
struct ThreadWaker(std::thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs a future to its end on this thread. wgpu's native futures are ready at once or soon, so
/// a parked thread is all the runtime they need (and saves a dependency for it).
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = std::task::Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        // A wake before this park makes it return at once, so none is missed
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{Context, ImageData};
    use crate::geom::{Rect, vec2};
    use crate::input::UiInput;
    use crate::software::SoftwareRenderer;

    #[test]
    fn rows_are_padded_to_what_wgpu_copies_and_unpadded_after() {
        assert_eq!(padded_stride(1), Some(256));
        assert_eq!(padded_stride(64), Some(256));
        assert_eq!(padded_stride(65), Some(512));
        // Two rows of one pixel each, 256 bytes apart
        let mut from = vec![0u8; 512];
        from[..4].copy_from_slice(&[1, 2, 3, 4]);
        from[256..260].copy_from_slice(&[5, 6, 7, 8]);
        let mut to = Vec::new();
        unpad_rows(&from, 256, 4, 2, &mut to);
        assert_eq!(to, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn the_clear_colour_is_premultiplied() {
        let c = clear_color(Color::rgba(1.0, 0.0, 0.0, 0.5));
        assert_eq!((c.r, c.g, c.a), (0.5, 0.0, 0.5));
        assert_eq!(clear_color(Color::BLACK), wgpu::Color::BLACK);
        assert_eq!(clear_color(Color::TRANSPARENT), wgpu::Color::TRANSPARENT);
    }

    #[test]
    fn an_image_larger_than_the_device_allows_is_refused_before_anything_is_made() {
        let too_large = |size| OffscreenError::TooLarge { size, max_side: 8192, max_buffer: 256 << 20 };
        assert_eq!(target_layout([100, 60], 8192, 256 << 20), Ok((512, 512 * 60)));
        assert_eq!(target_layout([8192, 8192], 8192, 256 << 20), Ok((32_768, 32_768 * 8192)));
        assert_eq!(target_layout([8193, 1], 8192, 256 << 20), Err(too_large([8193, 1])), "a side past the device's");
        assert_eq!(target_layout([1, 8193], 8192, 256 << 20), Err(too_large([1, 8193])));
        // Sides the texture takes, but whose readback is past the buffer limit
        assert_eq!(target_layout([8192, 8192], 8192, 64 << 20), Err(OffscreenError::TooLarge { size: [8192, 8192], max_side: 8192, max_buffer: 64 << 20 }));
        // A stride that would overflow u32
        assert_eq!(padded_stride(u32::MAX), None);
        assert_eq!(padded_stride(u32::MAX / 4 - 10), None, "rounding up to 256 overflows");
        let any = OffscreenError::TooLarge { size: [u32::MAX, u32::MAX], max_side: u32::MAX, max_buffer: u64::MAX };
        assert_eq!(target_layout([u32::MAX, u32::MAX], u32::MAX, u64::MAX), Err(any));
    }

    // The tests below draw with the software renderer, which draws as the GPU's pipeline does
    // and needs no GPU; the end-to-end tests (e2e/tests/offscreen.rs) check the same on wgpu.

    #[test]
    fn rendering_larger_than_the_device_allows_is_an_error() {
        let mut image = renderer([40, 40], ImageFormat::Rgba8);
        let side = image.max_side();
        let mut ctx = Context::new();
        let out = frame(&mut ctx, [40.0, 40.0]);
        image.set_size([side + 1, 1]);
        assert!(matches!(image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK), Err(OffscreenError::TooLarge { .. })));
        // And it still draws once the size is one it can
        image.set_size([40, 40]);
        assert_eq!(image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).map(|p| p.len()), Ok(40 * 40 * 4));
    }

    /// The bounds of the pixels drawn (not the black cleared to) in an Rgba8 image `w` wide.
    fn drawn_bounds(pixels: &[u8], w: usize) -> (usize, usize, usize, usize) {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for (i, p) in pixels.chunks(4).enumerate() {
            if p[0] > 60 {
                let (x, y) = (i % w, i / w);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        (x0, y0, x1, y1)
    }

    /// Text turned a quarter turn is drawn down the image, where level text runs across it
    /// (the shader turns each glyph as the painter placed it).
    #[test]
    fn turned_text_is_drawn_turned() {
        let mut image = renderer([120, 120], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let mut draw = |angle: f32| {
            let out = ctx.run(UiInput::default(), Rect::from_min_size(vec2(0.0, 0.0), vec2(120.0, 120.0)), |ui| {
                let g = ui.layout_text("MMMMMM", 16.0, None);
                ui.paint_galley_turned(vec2(60.0, 10.0), &g, Color::WHITE, angle);
            });
            let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).expect("drawn").to_vec();
            drawn_bounds(&pixels, 120)
        };
        // (Drawn twice each, so glyphs the atlas took in on the first frame are there)
        draw(0.0);
        let (x0, y0, x1, y1) = draw(0.0);
        assert!(x1 - x0 > 2 * (y1 - y0), "level: wider than tall ({x0},{y0})-({x1},{y1})");
        draw(std::f32::consts::FRAC_PI_2);
        let (x0, y0, x1, y1) = draw(std::f32::consts::FRAC_PI_2);
        assert!(y1 - y0 > 2 * (x1 - x0), "turned: taller than wide ({x0},{y0})-({x1},{y1})");
        assert!(x1 <= 61 && y0 >= 9, "turned down and to the left of where it starts ({x0},{y0})-({x1},{y1})");
    }

    /// A frame sent as remote frame bytes draws as the frame itself does.
    #[test]
    fn a_remote_frame_draws_as_it_was_drawn() {
        let mut image = renderer([80, 40], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let out = ctx.run(UiInput::default(), Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0)), |ui| {
            let g = ui.layout_text("MMM", 16.0, None);
            ui.paint_galley(vec2(10.0, 10.0), &g, Color::WHITE);
        });
        let here = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).expect("drawn").to_vec();
        let bytes = crate::remote::FrameEncoder::new().encode(&out, &mut ctx.fonts, [80.0, 40.0], 1.0).expect("a frame");
        let mut decoder = crate::remote::FrameDecoder::new();
        let decoded = decoder.decode(&bytes).expect("read back");
        let mut elsewhere = renderer([80, 40], ImageFormat::Rgba8);
        let there = elsewhere.render_with_updates(&decoded.atlas_updates, decoded.output, 1.0, Color::BLACK).expect("drawn");
        assert_eq!(drawn_bounds(there, 80), drawn_bounds(&here, 80));
        assert!(drawn_bounds(there, 80).0 < 80, "the text is drawn");
    }

    #[test]
    fn sizes_are_at_least_a_pixel() {
        assert_eq!(clamp_size([0, 30]), [1, 30]);
        assert_eq!(renderer([0, 30], ImageFormat::Rgba8).size(), [1, 30]);
    }

    #[test]
    fn a_future_runs_to_its_end_even_when_it_waits() {
        // A future that is pending once, waking itself from another thread
        let mut waited = false;
        let v = block_on(std::future::poll_fn(|cx| {
            if waited {
                return Poll::Ready(7);
            }
            waited = true;
            let waker = cx.waker().clone();
            std::thread::spawn(move || waker.wake());
            Poll::Pending
        }));
        assert_eq!(v, 7);
    }

    /// A renderer drawing on the CPU, as the GPU's does.
    fn renderer(size: [u32; 2], format: ImageFormat) -> SoftwareRenderer {
        SoftwareRenderer::new(size, format)
    }

    /// One blue pixel, an image of the app's own.
    fn blue() -> ImageData {
        ImageData { width: 1, height: 1, rgba: vec![0, 0, 255, 255] }
    }

    fn frame(ctx: &mut Context, size: [f32; 2]) -> FrameOutput {
        ctx.run(UiInput::default(), Rect::from_min_size(vec2(0.0, 0.0), vec2(size[0], size[1])), |ui| {
            ui.button("Save");
        })
    }

    #[test]
    fn a_frame_is_drawn_into_an_image_of_its_size() {
        let mut image = renderer([120, 60], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let out = frame(&mut ctx, [120.0, 60.0]);
        let clear = [0u8, 0, 0, 255];
        let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
        assert_eq!(pixels.len(), 120 * 60 * 4);
        assert!(pixels.chunks(4).all(|p| p[3] == 255), "an opaque clear leaves every pixel opaque");
        assert!(pixels.chunks(4).any(|p| p != clear), "the button was drawn");
    }

    #[test]
    fn a_new_size_gives_an_image_of_that_size() {
        let mut image = renderer([40, 40], ImageFormat::Bgra8);
        let mut ctx = Context::new();
        ctx.set_pixels_per_point(2.0);
        let out = frame(&mut ctx, [50.0, 30.0]);
        image.set_size([100, 60]);
        assert_eq!(image.size(), [100, 60]);
        let pixels = image.render(&mut ctx.fonts, &out, 2.0, Color::TRANSPARENT).unwrap();
        assert_eq!(pixels.len(), 100 * 60 * 4);
        assert!(pixels.chunks(4).any(|p| p[3] != 0), "the button was drawn over the transparent clear");
        // Premultiplied: no colour is brighter than its alpha allows
        assert!(pixels.chunks(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
    }

    #[test]
    fn layers_are_drawn_one_over_the_other() {
        let mut image = renderer([80, 40], ImageFormat::Rgba8);
        let (mut under, mut over) = (Context::new(), Context::new());
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
        // The first fills the image; the second covers its left half with something else
        let first = under.run(UiInput::default(), screen, |ui| ui.paint_rect(screen, Color::rgb(1.0, 0.0, 0.0), 0.0));
        let second = over.run(UiInput::default(), screen, |ui| ui.paint_rect(Rect::from_min_size(vec2(0.0, 0.0), vec2(40.0, 40.0)), Color::rgb(0.0, 0.0, 1.0), 0.0));
        let alone = image.render(&mut under.fonts, &first, 1.0, Color::BLACK).unwrap().to_vec();
        let both = image.render_layers(&mut [Layer::new(&mut under.fonts, &first), Layer::new(&mut over.fonts, &second)], 1.0, Color::BLACK).unwrap().to_vec();
        let at = |p: &[u8], x: usize| p[(20 * 80 + x) * 4..(20 * 80 + x) * 4 + 4].to_vec();
        assert_ne!(at(&both, 10), at(&alone, 10), "the second layer covers the left half");
        assert_eq!(at(&both, 70), at(&alone, 70), "and leaves the right half as the first drew it");
    }

    #[test]
    fn a_layer_drawn_with_other_fonts_than_before_uses_their_glyphs() {
        let mut image = renderer([120, 40], ImageFormat::Rgba8);
        let (mut a, mut b) = (Context::new(), Context::new());
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(120.0, 40.0));
        let first = a.run(UiInput::default(), screen, |ui| { ui.label("Save"); });
        let second = b.run(UiInput::default(), screen, |ui| { ui.label("Wolf"); });
        // Each atlas went up whole, a to layer 0's renderer and b to layer 1's
        image.render_layers(&mut [Layer::new(&mut a.fonts, &first), Layer::new(&mut b.fonts, &second)], 1.0, Color::BLACK).unwrap();
        assert_eq!((a.fonts.atlas().size(), a.fonts.atlas().generation()), (b.fonts.atlas().size(), b.fonts.atlas().generation()));
        // Now b is layer 0, whose renderer holds a's atlas of the same size and generation
        let reused = image.render(&mut b.fonts, &second, 1.0, Color::BLACK).unwrap().to_vec();
        let alone = renderer([120, 40], ImageFormat::Rgba8).render(&mut b.fonts, &second, 1.0, Color::BLACK).unwrap().to_vec();
        assert!(reused == alone, "b's text is drawn from b's glyphs, not a's");
    }

    #[test]
    fn two_renderers_of_one_fonts_each_get_the_glyphs_added_since_they_last_drew() {
        let (mut a, mut b) = (renderer([200, 60], ImageFormat::Rgba8), renderer([200, 60], ImageFormat::Rgba8));
        let mut ctx = Context::new();
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(200.0, 60.0));
        // Both draw a frame, so both hold the atlas as it was then
        let out = ctx.run(UiInput::default(), screen, |ui| { ui.label("."); });
        a.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
        b.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
        // New glyphs, in the same atlas: a takes its changes first, and b must still get them
        let out = ctx.run(UiInput::default(), screen, |ui| { ui.label("WWWW MMMM"); });
        let first = a.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap().to_vec();
        let second = b.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap().to_vec();
        assert!(first.chunks(4).any(|p| p[0] > 100), "the text was drawn");
        assert!(first == second, "the same frame from the same fonts draws the same in both");
    }

    /// Draws `out` with layer 0's renderer prepared as on another thread: given the atlas
    /// changes it holds none of yet (`Atlas::update_since`), not the fonts.
    fn render_threaded(image: &mut SoftwareRenderer, fonts: &mut Fonts, out: &FrameOutput) -> Vec<u8> {
        let size = image.size();
        let layer = image.layer(0);
        let updates: Vec<_> = fonts.atlas_mut().update_since(layer.atlas_held()).into_iter().collect();
        // (Prepared on a thread of its own, as an app's drawing thread does)
        std::thread::scope(|s| s.spawn(|| layer.prepare_with_updates(&updates, out, size, 1.0)).join().expect("prepared"));
        image.paint_prepared(1, Color::BLACK).unwrap().to_vec()
    }

    /// The image a renderer given the fonts themselves draws of `out`.
    fn render_fresh(fonts: &mut Fonts, out: &FrameOutput, size: [u32; 2]) -> Vec<u8> {
        renderer(size, ImageFormat::Rgba8).render(fonts, out, 1.0, Color::BLACK).unwrap().to_vec()
    }

    fn button(ctx: &mut Context, text: &str) -> FrameOutput {
        ctx.run(UiInput::default(), Rect::from_min_size(vec2(0.0, 0.0), vec2(128.0, 64.0)), |ui| {
            ui.button(text);
        })
    }

    /// A renderer sharing another's atlas draws with the glyphs applied to that one, those
    /// applied later too, without being given any itself.
    #[test]
    fn a_renderer_sharing_an_atlas_draws_its_glyphs() {
        let mut image = renderer([128, 64], ImageFormat::Rgba8);
        let size = image.size();
        let mut ctx = Context::new();
        let mut holder = renderer([128, 64], ImageFormat::Rgba8);
        let holder = holder.layer(0);
        image.layer(0).share_atlas(holder);
        assert!(image.layer(0).shares_atlas_with(holder));
        for text in ["Save", "Save Q"] {
            let out = button(&mut ctx, text);
            let updates: Vec<_> = ctx.fonts.atlas_mut().update_since(holder.atlas_held()).into_iter().collect();
            holder.apply_atlas_updates(&updates);
            image.layer(0).prepare_with_updates(&[], &out, size, 1.0);
            let shared = image.paint_prepared(1, Color::BLACK).unwrap().to_vec();
            let fresh = render_fresh(&mut ctx.fonts, &out, [128, 64]);
            assert!(shared == fresh, "{text}: drawn as a renderer given the fonts draws it");
        }
    }

    #[test]
    fn a_renderer_on_another_thread_made_again_gets_the_whole_atlas() {
        let mut image = renderer([128, 64], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let out = button(&mut ctx, "Save");
        let first = render_threaded(&mut image, &mut ctx.fonts, &out);
        assert!(first.chunks(4).any(|p| p[0] > 100), "the button's text was drawn");
        // The renderer is made again (device lost, window made again), the fonts kept
        image.replace_layer(0);
        let out = button(&mut ctx, "Save");
        assert!(render_threaded(&mut image, &mut ctx.fonts, &out) == first, "the same frame draws the same");
        // A new glyph: it gets that, and still has the others
        let out = button(&mut ctx, "Save Q");
        let threaded = render_threaded(&mut image, &mut ctx.fonts, &out);
        let fresh = render_fresh(&mut ctx.fonts, &out, [128, 64]);
        assert!(threaded == fresh, "drawn as a renderer given the fonts draws it");
    }

    #[test]
    fn a_renderer_on_another_thread_given_other_fonts_and_back_gets_the_whole_atlas() {
        let mut image = renderer([128, 64], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let out = button(&mut ctx, "Save");
        render_threaded(&mut image, &mut ctx.fonts, &out);
        let first = std::mem::replace(&mut ctx.fonts, crate::text::test_fonts());
        let out = button(&mut ctx, "Open");
        render_threaded(&mut image, &mut ctx.fonts, &out);
        ctx.fonts = first;
        let out = button(&mut ctx, "Save Q");
        let threaded = render_threaded(&mut image, &mut ctx.fonts, &out);
        let fresh = render_fresh(&mut ctx.fonts, &out, [128, 64]);
        assert!(threaded == fresh, "drawn from the first fonts' glyphs, all of them");
    }

    #[test]
    fn an_image_the_context_loaded_is_drawn_until_it_is_freed() {
        let mut image = renderer([80, 40], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let id = ctx.load_image(1, 1, vec![0, 0, 255, 255]).unwrap();
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
        let frame = |ctx: &mut Context| ctx.run(UiInput::default(), screen, |ui| ui.paint_image(id, Rect::from_min_size(vec2(40.0, 0.0), vec2(40.0, 40.0)), Color::WHITE));
        let blue_at = |image: &mut SoftwareRenderer, ctx: &mut Context| {
            let out = frame(ctx);
            let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
            let at = &pixels[(20 * 80 + 70) * 4..(20 * 80 + 70) * 4 + 4];
            at[2] > 200 && at[0] < 50
        };
        assert!(blue_at(&mut image, &mut ctx), "uploaded with the frame and drawn");
        assert!(blue_at(&mut image, &mut ctx), "and again, uploaded once");
        ctx.free_image(id);
        assert!(!blue_at(&mut image, &mut ctx), "dropped once freed");
    }

    /// Two contexts drawn by one renderer give their first images the same id (2026-12-03): the
    /// second's, too large to upload, left the first's drawn in its place.
    #[test]
    fn an_image_too_large_to_upload_draws_nothing_not_the_one_before_it() {
        let mut image = renderer([80, 40], ImageFormat::Rgba8);
        let too_wide = image.max_side() + 1;
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
        let blue_at = |image: &mut SoftwareRenderer, ctx: &mut Context, id: crate::paint::TextureId| {
            let out = ctx.run(UiInput::default(), screen, |ui| ui.paint_image(id, Rect::from_min_size(vec2(40.0, 0.0), vec2(40.0, 40.0)), Color::WHITE));
            let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
            pixels[(20 * 80 + 70) * 4 + 2] > 200
        };
        let mut first = Context::new();
        let a = first.load_image(1, 1, vec![0, 0, 255, 255]).unwrap();
        assert!(blue_at(&mut image, &mut first, a));
        let mut second = Context::new();
        let b = second.load_image(too_wide, 1, vec![255; too_wide as usize * 4]).unwrap();
        assert_eq!(a, b, "the same id");
        assert!(!blue_at(&mut image, &mut second, b));
    }

    /// Colours blend as a browser blends them, in sRGB values: a faint white line (6.3% alpha, as
    /// the web themes' background patterns are) over black comes out about 16 of 255, not the 71
    /// blending in linear light gave, which made the patterns read as content (2026-12-05).
    #[test]
    fn faint_white_over_black_blends_as_a_browser_does() {
        for format in [ImageFormat::Rgba8, ImageFormat::Bgra8] {
            let mut image = renderer([20, 20], format);
            let mut ctx = Context::new();
            let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(20.0, 20.0));
            let out = ctx.run(UiInput::default(), screen, |ui| ui.paint_rect(screen, Color::WHITE.alpha(0.063), 0.0));
            let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
            let at = &pixels[(10 * 20 + 10) * 4..(10 * 20 + 10) * 4 + 3];
            assert!(at.iter().all(|c| c.abs_diff(16) <= 2), "{format:?}: {at:?}");
        }
    }

    /// A decoded image's pixels are sRGB values, drawn as they are: a midtone grey (and each
    /// channel) comes out the same on an sRGB target, neither brighter (taken for linear and
    /// encoded again) nor darker (decoded twice). (2026-12-03: a pure blue test couldn't tell.)
    #[test]
    fn an_images_midtones_are_drawn_as_they_are() {
        for format in [ImageFormat::Rgba8, ImageFormat::Bgra8] {
            let mut image = renderer([40, 40], format);
            let mut ctx = Context::new();
            let id = ctx.load_image(1, 1, vec![128, 64, 192, 255]).unwrap();
            let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(40.0, 40.0));
            let out = ctx.run(UiInput::default(), screen, |ui| ui.paint_image(id, screen, Color::WHITE));
            let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
            let at = &pixels[(20 * 40 + 20) * 4..(20 * 40 + 20) * 4 + 3];
            let rgb = if format == ImageFormat::Bgra8 { [at[2], at[1], at[0]] } else { [at[0], at[1], at[2]] };
            for (got, want) in rgb.into_iter().zip([128u8, 64, 192]) {
                assert!(got.abs_diff(want) <= 2, "{format:?}: {rgb:?} for [128, 64, 192]");
            }
        }
    }

    /// Image data an app made by hand that can't be what it says (no width or height, or
    /// fewer bytes than its size needs) is never uploaded: nothing is drawn for it, not what
    /// was there before, and nothing panics (2026-12-03: it went to wgpu as it was).
    #[test]
    fn image_data_that_cant_be_its_size_draws_nothing() {
        let mut image = renderer([80, 40], ImageFormat::Rgba8);
        let mut ctx = Context::new();
        let id = ctx.load_image(1, 1, vec![0, 0, 255, 255]).unwrap();
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
        let frame = |image: &mut SoftwareRenderer, ctx: &mut Context, data: Option<ImageData>| {
            let mut out = ctx.run(UiInput::default(), screen, |ui| ui.paint_image(id, Rect::from_min_size(vec2(40.0, 0.0), vec2(40.0, 40.0)), Color::WHITE));
            if let Some(d) = data {
                let mut images = (*out.images).clone();
                images.insert(id.0, std::sync::Arc::new(d));
                out.images = std::sync::Arc::new(images);
            }
            let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
            pixels[(20 * 80 + 70) * 4 + 2] > 200
        };
        assert!(frame(&mut image, &mut ctx, None), "drawn");
        // (And sizes whose byte count overflows: checked before it's counted, 2026-12-03)
        for bad in [ImageData { width: 0, height: 1, rgba: vec![] }, ImageData { width: 2, height: 2, rgba: vec![0, 0, 255, 255] }, ImageData { width: u32::MAX, height: u32::MAX, rgba: vec![0; 4] }] {
            assert!(!frame(&mut image, &mut ctx, Some(bad)), "nothing drawn, not the image before");
        }
    }

    /// A frame's images under ids the renderer keeps for textures of the app's own
    /// (`register_texture`) are passed over: they never replace one, nor take it away once
    /// they're gone (2026-12-03: one made by hand under such an id did both).
    #[test]
    fn frame_images_never_replace_or_drop_the_apps_own_textures() {
        let mut image = renderer([80, 40], ImageFormat::Rgba8);
        let id = image.layer(0).register_texture(blue());
        assert!(id.0 < crate::context::LOADED_IMAGE_IDS);
        let mut ctx = Context::new();
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
        let mut frame = |image: &mut SoftwareRenderer, red_over_it: bool| {
            let mut out = ctx.run(UiInput::default(), screen, |ui| ui.paint_image(id, Rect::from_min_size(vec2(40.0, 0.0), vec2(40.0, 40.0)), Color::WHITE));
            if red_over_it {
                let mut images = (*out.images).clone();
                images.insert(id.0, std::sync::Arc::new(ImageData { width: 1, height: 1, rgba: vec![255, 0, 0, 255] }));
                out.images = std::sync::Arc::new(images);
            }
            let pixels = image.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
            let at = &pixels[(20 * 80 + 70) * 4..(20 * 80 + 70) * 4 + 3];
            at[2] > 200 && at[0] < 50
        };
        assert!(frame(&mut image, true), "still the app's own blue, not the frame's red");
        assert!(frame(&mut image, false), "and still there once the frame's is gone");
    }

    #[test]
    fn a_renderer_with_no_atlas_yet_still_draws_shapes_and_images() {
        let mut image = renderer([80, 40], ImageFormat::Rgba8);
        // A blue image of the app's own, drawn over the right half
        let id = image.layer(0).register_texture(blue());
        let mut ctx = Context::new();
        let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
        let out = ctx.run(UiInput::default(), screen, |ui| {
            ui.paint_rect(Rect::from_min_size(vec2(0.0, 0.0), vec2(40.0, 40.0)), Color::rgb(1.0, 0.0, 0.0), 0.0);
            ui.paint_image(id, Rect::from_min_size(vec2(40.0, 0.0), vec2(40.0, 40.0)), Color::WHITE);
        });
        // No atlas changes given (they went to another renderer)
        image.layer(0).prepare_with_updates(&[], &out, [80, 40], 1.0);
        let pixels = image.paint_prepared(1, Color::BLACK).unwrap();
        let at = |x: usize| &pixels[(20 * 80 + x) * 4..(20 * 80 + x) * 4 + 4];
        assert!(at(10)[0] > 200 && at(10)[2] < 50, "the rectangle was drawn");
        assert!(at(70)[2] > 200 && at(70)[0] < 50, "the image was drawn");
    }

    /// A failed wait for the GPU drops the target, whose buffer's map is still pending, so the
    /// next render makes a new one (2026-12-03: it mapped the pending one again and panicked).
    #[test]
    fn a_failed_wait_drops_the_target_and_a_good_one_keeps_it() {
        let mut target = Some(1);
        assert!(forget_on_failed_wait(&mut target, Ok::<(), String>(())).is_ok());
        assert_eq!(target, Some(1));
        let failed = forget_on_failed_wait(&mut target, Err::<(), String>("lost".into()));
        assert!(matches!(failed, Err(OffscreenError::Poll(ref e)) if e == "lost"));
        assert_eq!(target, None);
    }
}
