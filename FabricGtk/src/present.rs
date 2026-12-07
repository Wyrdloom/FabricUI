//! Presenting an area's frames with the GPU: each is drawn straight into a wgpu surface on a
//! Wayland subsurface of the area's window (`wayland::Subsurface`), placed under the window's own
//! surface where the area is. GTK keeps drawing the rest of the window (and what's over the area:
//! popups, web views, drawers) into its own surface, and leaves the area's place in it clear, so
//! the subsurface shows through there. No frame is read back or painted by cairo, and GTK doesn't
//! composite the window for one.

use crate::gpu::Gpu;
use crate::wayland::{Subsurface, Wayland};
use fabric_ui::{Color, FrameOutput, OffscreenRenderer};
use fabric_ui::Fonts;
use std::rc::Rc;

/// The format frames are drawn in: the one the areas' renderers draw in (`ImageFormat::Bgra8`),
/// which every Vulkan driver presents on Wayland.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// Why a frame wasn't presented.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missed {
    /// Not now (the window hidden, or the swapchain busy): tried again with the next frame.
    Skipped,
    /// The surface can't be presented on: the area goes back to cairo.
    Failed(String),
}

/// A frame to present: its output, its size in pixels and scale, and what it's drawn over.
pub struct Frame<'a> {
    pub out: &'a FrameOutput,
    pub pixels: [u32; 2],
    pub scale: i32,
    pub clear: Color,
}

/// An area's surface, and the subsurface it's on.
pub struct Presenter {
    // (Dropped before the subsurface it's made on)
    surface: wgpu::Surface<'static>,
    sub: Subsurface,
    gpu: Gpu,
    config: wgpu::SurfaceConfiguration,
    /// The size and scale last presented at (None: nothing presented yet).
    presented: Option<([u32; 2], i32)>,
    /// How its frames' alpha is shown: opaque, and premultiplied for a see-through clear colour
    /// (`FabricArea::set_clear_color`), where the driver has it.
    opaque: wgpu::CompositeAlphaMode,
    see_through: Option<wgpu::CompositeAlphaMode>,
}

impl Presenter {
    /// A surface on a new subsurface of `parent` (a window's `wl_surface`). Fails where the GPU
    /// can't present on it, or not in a format the renderers draw in.
    pub fn new(wl: &Rc<Wayland>, parent: *mut crate::wayland::Proxy, gpu: &Gpu) -> Result<Presenter, String> {
        use wgpu::rwh::{RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle};
        let sub = Subsurface::new(wl, parent).ok_or("no subsurface")?;
        let display = std::ptr::NonNull::new(wl.display()).ok_or("no display")?;
        let window = std::ptr::NonNull::new(sub.surface().cast()).ok_or("no surface")?;
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display))),
            raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(window)),
        };
        // SAFETY: the display is GDK's, open as long as the app runs, and the surface is the
        // subsurface's, which outlives this (fields drop in order)
        let surface = unsafe { gpu.instance.create_surface_unsafe(target) }.map_err(|e| e.to_string())?;
        if !gpu.adapter.is_surface_supported(&surface) {
            return Err("the GPU can't present on it".into());
        }
        let caps = surface.get_capabilities(&gpu.adapter);
        if !caps.formats.contains(&FORMAT) {
            return Err(format!("no {FORMAT:?} to present in (only {:?})", caps.formats));
        }
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: FORMAT,
            width: 1,
            height: 1,
            present_mode: present_mode(&caps.present_modes),
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
            desired_maximum_frame_latency: 2,
        };
        let (opaque, see_through) = alpha_modes(&caps.alpha_modes);
        let config = wgpu::SurfaceConfiguration { alpha_mode: opaque, ..config };
        Ok(Presenter { surface, sub, gpu: gpu.clone(), config, presented: None, opaque, see_through })
    }

    pub fn subsurface(&mut self) -> &mut Subsurface {
        &mut self.sub
    }

    /// The window surface it's under.
    pub fn parent(&self) -> *mut crate::wayland::Proxy {
        self.sub.parent()
    }

    /// Its own `wl_surface`.
    pub fn surface(&self) -> *mut crate::wayland::Proxy {
        self.sub.surface()
    }

    /// Whether frames wait for the compositor (Fifo): then none is presented before the last
    /// one's frame callback came.
    pub fn waits(&self) -> bool {
        self.config.present_mode == wgpu::PresentMode::Fifo
    }

    /// Whether a frame `pixels` in size at `scale` would show a different size than the last
    /// one presented (or none was).
    pub fn stale(&self, pixels: [u32; 2], scale: i32) -> bool {
        self.presented != Some((pixels, scale))
    }

    /// Draws `frame` into the surface and presents it. `before_commit` runs just before it's
    /// committed (for a frame callback).
    pub fn present(&mut self, renderer: &mut OffscreenRenderer, fonts: &mut Fonts, frame: &Frame<'_>, before_commit: impl FnOnce(&Subsurface)) -> Result<(), Missed> {
        let &Frame { out, pixels, scale, clear } = frame;
        let max = self.gpu.device.limits().max_texture_dimension_2d;
        if pixels[0] > max || pixels[1] > max {
            return Err(Missed::Failed(format!("{} × {} is larger than the GPU draws", pixels[0], pixels[1])));
        }
        let alpha = if clear.0[3] < 1.0 { self.see_through.unwrap_or(self.opaque) } else { self.opaque };
        if (self.config.width, self.config.height) != (pixels[0], pixels[1]) || self.presented.is_none() || self.config.alpha_mode != alpha {
            self.config.width = pixels[0];
            self.config.height = pixels[1];
            self.config.alpha_mode = alpha;
            self.surface.configure(&self.gpu.device, &self.config);
        }
        let mut tried = false;
        let texture = loop {
            match self.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => break t,
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return Err(Missed::Skipped),
                wgpu::CurrentSurfaceTexture::Outdated if !tried => {
                    tried = true;
                    self.surface.configure(&self.gpu.device, &self.config);
                }
                other => return Err(Missed::Failed(format!("{other:?}"))),
            }
        };
        let view = texture.texture.create_view(&Default::default());
        let (device, queue) = (renderer.device().clone(), renderer.queue().clone());
        let ui = renderer.renderer(0);
        ui.prepare(&device, &queue, fonts, out, pixels, scale as f32);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FabricGtk frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear_color(clear)), store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            ui.paint(&mut pass, pixels);
        }
        queue.submit([encoder.finish()]);
        self.sub.set_buffer_scale(scale);
        before_commit(&self.sub);
        texture.present();
        self.presented = Some((pixels, scale));
        Ok(())
    }
}

/// Mailbox where the driver has it (never waits: frames are paced by the compositor's frame
/// callbacks), else Fifo, which every driver has.
fn present_mode(modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if modes.contains(&wgpu::PresentMode::Mailbox) { wgpu::PresentMode::Mailbox } else { wgpu::PresentMode::Fifo }
}

/// The alpha modes for opaque frames, and for see-through ones where there's one (premultiplied,
/// as frames are drawn).
fn alpha_modes(modes: &[wgpu::CompositeAlphaMode]) -> (wgpu::CompositeAlphaMode, Option<wgpu::CompositeAlphaMode>) {
    use wgpu::CompositeAlphaMode as A;
    let opaque = if modes.contains(&A::Opaque) { A::Opaque } else { modes.first().copied().unwrap_or(A::Auto) };
    (opaque, modes.contains(&A::PreMultiplied).then_some(A::PreMultiplied))
}

/// The clear colour premultiplied, as the offscreen renderer clears.
fn clear_color(c: Color) -> wgpu::Color {
    let [r, g, b, a] = c.0;
    let a = a.clamp(0.0, 1.0) as f64;
    wgpu::Color { r: r as f64 * a, g: g as f64 * a, b: b as f64 * a, a }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailbox_is_chosen_where_the_driver_has_it_and_fifo_otherwise() {
        assert_eq!(present_mode(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox]), wgpu::PresentMode::Mailbox);
        assert_eq!(present_mode(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Immediate]), wgpu::PresentMode::Fifo);
    }

    #[test]
    fn see_through_frames_are_shown_premultiplied_where_the_driver_has_it() {
        use wgpu::CompositeAlphaMode as A;
        assert_eq!(alpha_modes(&[A::Opaque, A::PreMultiplied]), (A::Opaque, Some(A::PreMultiplied)));
        assert_eq!(alpha_modes(&[A::Opaque]), (A::Opaque, None));
        assert_eq!(alpha_modes(&[A::Inherit]), (A::Inherit, None));
    }
}
