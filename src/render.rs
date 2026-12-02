//! Draws a frame's quads with wgpu in one render pass.

use crate::context::FrameOutput;
use crate::geom::Rect;
use crate::paint::{DrawCmd, Quad, TextureId};
use crate::text::Fonts;
use std::collections::HashMap;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    screen: [f32; 2],
    atlas: [f32; 2],
    ppp: f32,
    srgb_target: f32,
    _pad: [f32; 2],
}

struct AtlasTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    size: u32,
    generation: u32,
}

/// Renders FabricUI frames. Create one per target format.
pub struct UiRenderer {
    pipeline: wgpu::RenderPipeline,
    texture_layout: wgpu::BindGroupLayout,
    globals: wgpu::BindGroup,
    uniforms: wgpu::Buffer,
    atlas: Option<AtlasTexture>,
    textures: HashMap<u32, wgpu::BindGroup>,
    next_texture: u32,
    quads: wgpu::Buffer,
    quad_capacity: u64,
    cmds: Vec<DrawCmd>,
    /// Target size in pixels and pixels per point, for scissor rects.
    screen_px: [u32; 2],
    ppp: f32,
    srgb_target: bool,
}

impl UiRenderer {
    /// A renderer drawing into targets of `format` (no depth, single sample).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> UiRenderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FabricUI"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ui.wgsl").into()),
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FabricUI globals"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FabricUI texture"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FabricUI uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FabricUI sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let globals = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FabricUI globals"),
            layout: &globals_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FabricUI"),
            bind_group_layouts: &[Some(&globals_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x2, 4 => Uint32
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FabricUI"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let quad_capacity = 4096;
        let quads = Self::quad_buffer(device, quad_capacity);
        UiRenderer {
            pipeline,
            texture_layout,
            globals,
            uniforms,
            atlas: None,
            textures: HashMap::new(),
            next_texture: 1,
            quads,
            quad_capacity,
            cmds: Vec::new(),
            screen_px: [1, 1],
            ppp: 1.0,
            srgb_target: format.is_srgb(),
        }
    }

    fn quad_buffer(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FabricUI quads"),
            size: capacity * std::mem::size_of::<Quad>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn texture_bind_group(&self, device: &wgpu::Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FabricUI texture"),
            layout: &self.texture_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }],
        })
    }

    /// Makes `view` drawable with `ui.image(id, size)`.
    pub fn register_texture(&mut self, device: &wgpu::Device, view: &wgpu::TextureView) -> TextureId {
        let id = self.next_texture;
        self.next_texture += 1;
        let bg = self.texture_bind_group(device, view);
        self.textures.insert(id, bg);
        TextureId(id)
    }

    /// Points a registered texture at a new view (after a resize, say).
    pub fn update_texture(&mut self, device: &wgpu::Device, id: TextureId, view: &wgpu::TextureView) {
        let bg = self.texture_bind_group(device, view);
        self.textures.insert(id.0, bg);
    }

    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.remove(&id.0);
    }

    /// Uploads a frame: its quads, the glyph atlas changes and the screen size.
    /// `screen_px` is the target size in pixels; `ppp` the pixels per UI point.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, fonts: &mut Fonts, out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        self.upload_atlas(device, queue, fonts);
        self.prepare_frame(device, queue, out, screen_px, ppp);
    }

    fn prepare_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        let needed = out.quads.len() as u64;
        if needed > self.quad_capacity {
            self.quad_capacity = needed.next_power_of_two();
            self.quads = Self::quad_buffer(device, self.quad_capacity);
        }
        if !out.quads.is_empty() {
            queue.write_buffer(&self.quads, 0, bytemuck::cast_slice(&out.quads));
        }
        self.cmds = out.cmds.clone();
        self.screen_px = screen_px;
        self.ppp = ppp;
        let atlas = self.atlas.as_ref().map(|a| a.size).unwrap_or(1) as f32;
        let uniforms = Uniforms {
            screen: [screen_px[0] as f32 / ppp, screen_px[1] as f32 / ppp],
            atlas: [atlas, atlas],
            ppp,
            srgb_target: if self.srgb_target { 1.0 } else { 0.0 },
            _pad: [0.0; 2],
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
    }

    /// Like `prepare`, for a renderer on another thread than the UI: applies atlas `updates`
    /// (in order, from `Atlas::take_update`) instead of reading the fonts.
    pub fn prepare_with_updates(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, updates: &[crate::text::AtlasUpdate], out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        for u in updates {
            let fits = self.atlas.as_ref().is_some_and(|a| a.size == u.size && a.generation == u.generation);
            if !fits {
                self.create_atlas(device, u.size, u.generation);
            }
            let (w, h) = (u.region[2] - u.region[0], u.region[3] - u.region[1]);
            if w > 0 && h > 0 {
                let a = self.atlas.as_ref().unwrap();
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &a.texture, mip_level: 0, origin: wgpu::Origin3d { x: u.region[0], y: u.region[1], z: 0 }, aspect: wgpu::TextureAspect::All },
                    &u.data,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
                    wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
            }
        }
        self.prepare_frame(device, queue, out, screen_px, ppp);
    }

    fn create_atlas(&mut self, device: &wgpu::Device, size: u32, generation: u32) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FabricUI glyph atlas"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind_group = self.texture_bind_group(device, &view);
        self.atlas = Some(AtlasTexture { texture, bind_group, size, generation });
    }

    fn upload_atlas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, fonts: &mut Fonts) {
        let atlas = fonts.atlas_mut();
        let recreate = self.atlas.as_ref().is_none_or(|a| a.size != atlas.size() || a.generation != atlas.generation());
        if recreate {
            let size = atlas.size();
            self.create_atlas(device, size, atlas.generation());
            // Everything goes up
            let _ = atlas.take_dirty();
            let a = self.atlas.as_ref().unwrap();
            Self::write_region(queue, &a.texture, atlas.pixels(), size, [0, 0, size, size]);
            return;
        }
        if let Some(d) = atlas.take_dirty() {
            let a = self.atlas.as_ref().unwrap();
            Self::write_region(queue, &a.texture, atlas.pixels(), atlas.size(), d);
        }
    }

    fn write_region(queue: &wgpu::Queue, texture: &wgpu::Texture, pixels: &[u8], size: u32, r: [u32; 4]) {
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        if w == 0 || h == 0 {
            return;
        }
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in r[1]..r[3] {
            let s = ((y * size + r[0]) * 4) as usize;
            data.extend_from_slice(&pixels[s..s + w as usize * 4]);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x: r[0], y: r[1], z: 0 }, aspect: wgpu::TextureAspect::All },
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }

    /// Draws the prepared frame into `pass`, whose target is `target_px` in size. That can differ
    /// from the size the frame was prepared for (the window was resized in between): drawing is
    /// clipped to whichever is smaller, since a scissor rect past the target is an error.
    pub fn paint(&self, pass: &mut wgpu::RenderPass<'_>, target_px: [u32; 2]) {
        let Some(atlas) = &self.atlas else { return };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_vertex_buffer(0, self.quads.slice(..));
        let bounds = [self.screen_px[0].min(target_px[0]), self.screen_px[1].min(target_px[1])];
        for c in &self.cmds {
            let Some([x, y, w, h]) = scissor(c.clip, self.ppp, bounds) else { continue };
            let bg = if c.texture == TextureId::FONT { Some(&atlas.bind_group) } else { self.textures.get(&c.texture.0) };
            let Some(bg) = bg else { continue };
            pass.set_bind_group(1, bg, &[]);
            pass.set_scissor_rect(x, y, w, h);
            pass.draw(0..6, c.quads.clone());
        }
    }
}

/// The scissor rect (x, y, width, height in pixels) for a clip rect in UI points, kept inside a
/// target `bounds` pixels in size; None when nothing of it is inside.
fn scissor(clip: Rect, ppp: f32, bounds: [u32; 2]) -> Option<[u32; 4]> {
    let [bw, bh] = [bounds[0] as f32, bounds[1] as f32];
    let x0 = (clip.min.x * ppp).floor().clamp(0.0, bw) as u32;
    let y0 = (clip.min.y * ppp).floor().clamp(0.0, bh) as u32;
    let x1 = (clip.max.x * ppp).ceil().clamp(0.0, bw) as u32;
    let y1 = (clip.max.y * ppp).ceil().clamp(0.0, bh) as u32;
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scissor_stays_inside_a_smaller_target() {
        // The panel was laid out for 1440 rows, but the window came up 1413 tall
        let clip = Rect::from_min_size(crate::vec2(0.0, 0.0), crate::vec2(400.0, 1440.0));
        assert_eq!(scissor(clip, 1.0, [400, 1413]), Some([0, 0, 400, 1413]));
        // Wholly below the target: nothing to draw
        let below = Rect::from_min_size(crate::vec2(0.0, 1420.0), crate::vec2(400.0, 20.0));
        assert_eq!(scissor(below, 1.0, [400, 1413]), None);
        // Pixels per point scale the clip
        let half = Rect::from_min_size(crate::vec2(10.0, 10.0), crate::vec2(20.0, 20.0));
        assert_eq!(scissor(half, 2.0, [400, 400]), Some([20, 20, 40, 40]));
    }
}
