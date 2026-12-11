//! Draws a frame's quads with wgpu in one render pass.

use crate::context::{FrameOutput, ImageData, LoadedImages};
use crate::geom::Rect;
use crate::paint::{DrawCmd, Quad, TextureId};
use crate::text::Fonts;
use std::collections::HashMap;
use std::sync::Arc;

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
    of: AtlasKey,
    /// The atlas's change number this texture has every change up to (`Atlas::changed_since`):
    /// its own, so renderers sharing one `Fonts` (popups drawn apart, a window and an image of
    /// it) each get every glyph, whichever prepares first.
    seen: u64,
}

/// Which atlas a texture holds: its id, size and generation. Two atlases (of two `Fonts`) can
/// have the same size and generation, so the id tells them apart.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct AtlasKey {
    pub(crate) id: u64,
    pub(crate) size: u32,
    pub(crate) generation: u32,
}

impl AtlasKey {
    pub(crate) fn of(atlas: &crate::text::Atlas) -> AtlasKey {
        AtlasKey { id: atlas.id(), size: atlas.size(), generation: atlas.generation() }
    }
}

/// A glyph atlas texture, which renderers drawing from the same `Fonts` may share.
type SharedAtlas = Arc<std::sync::Mutex<Option<AtlasTexture>>>;

/// Renders FabricUI frames. Create one per target format.
pub struct UiRenderer {
    pipeline: wgpu::RenderPipeline,
    texture_layout: wgpu::BindGroupLayout,
    globals: wgpu::BindGroup,
    uniforms: wgpu::Buffer,
    /// Its glyph atlas texture (None: none yet), which other renderers may share (see
    /// `share_atlas`).
    atlas: SharedAtlas,
    /// An empty 1 × 1 texture, bound for the atlas's commands while there is no atlas texture:
    /// their solid shapes are still drawn, and their glyphs aren't.
    blank: wgpu::BindGroup,
    textures: HashMap<u32, wgpu::BindGroup>,
    next_texture: u32,
    /// The images loaded with `Context::load_image` that are uploaded, as they were given.
    loaded: HashMap<u32, Arc<ImageData>>,
    quads: wgpu::Buffer,
    quad_capacity: u64,
    /// How many of the frame's quads are in `quads` (all of them, unless there were more than
    /// the device's largest buffer holds).
    quad_count: u32,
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
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x2, 4 => Uint32, 5 => Uint32
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FabricUI"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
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
        let blank = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FabricUI blank"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let blank = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FabricUI blank"),
            layout: &texture_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&blank.create_view(&Default::default())) }],
        });
        UiRenderer {
            pipeline,
            texture_layout,
            globals,
            uniforms,
            atlas: Default::default(),
            blank,
            textures: HashMap::new(),
            next_texture: 1,
            loaded: HashMap::new(),
            quads,
            quad_capacity,
            quad_count: 0,
            cmds: Vec::new(),
            screen_px: [1, 1],
            ppp: 1.0,
            srgb_target: format.has_srgb_suffix(),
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
    ///
    /// Give a view of a format that isn't sRGB (`Rgba8Unorm`, not `Rgba8UnormSrgb`) holding sRGB values: Fabric UI
    /// draws and blends colours as the sRGB values they are, so an sRGB view, decoded to linear light when sampled,
    /// comes out darker.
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

    /// Uploads the images loaded since the last frame, and drops those freed.
    fn sync_images(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, images: &LoadedImages) {
        let textures = &mut self.textures;
        self.loaded.retain(|id, _| {
            let kept = images.contains_key(id);
            if !kept {
                textures.remove(id);
            }
            kept
        });
        let most = device.limits().max_texture_dimension_2d;
        // (Only the ids images are loaded under: those below are textures of the app's own
        // (`register_texture`), never replaced nor dropped by a frame's images, as one made by
        // hand under such an id did, 2026-12-03)
        for (&id, image) in images.range(crate::context::LOADED_IMAGE_IDS..) {
            if self.loaded.get(&id).is_some_and(|had| Arc::ptr_eq(had, image)) {
                continue;
            }
            // (Too large for this device, or not what it says it is: no width or height, or
            // fewer bytes than its size needs, as image data made by hand can be: left out,
            // drawing nothing, not what was there before. It went to wgpu, which panicked,
            // 2026-12-03)
            // (Counted only once the sides are known to fit, and checked: sides past u32's reach
            // overflowed counting their bytes, 2026-12-03)
            if !image_fits(image, most) {
                self.textures.remove(&id);
                self.loaded.insert(id, image.clone());
                continue;
            }
            let size = wgpu::Extent3d { width: image.width, height: image.height, depth_or_array_layers: 1 };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("FabricUI image"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(texture.as_image_copy(), &image.rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(image.width * 4), rows_per_image: Some(image.height) }, size);
            let bg = self.texture_bind_group(device, &texture.create_view(&Default::default()));
            self.textures.insert(id, bg);
            self.loaded.insert(id, image.clone());
        }
    }

    fn prepare_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        self.sync_images(device, queue, &out.images);
        let capacity = quad_capacity(self.quad_capacity, out.quads.len() as u64, device.limits().max_buffer_size);
        if capacity != self.quad_capacity {
            self.quad_capacity = capacity;
            self.quads = Self::quad_buffer(device, self.quad_capacity);
        }
        // (Quads past what the largest buffer holds aren't drawn: more than a screen shows)
        let count = (out.quads.len() as u64).min(self.quad_capacity) as usize;
        self.quad_count = count as u32;
        if count > 0 {
            queue.write_buffer(&self.quads, 0, bytemuck::cast_slice(&out.quads[..count]));
        }
        self.cmds = out.cmds.clone();
        self.screen_px = screen_px;
        self.ppp = ppp;
        let atlas = self.atlas_key().map(|k| k.size).unwrap_or(1) as f32;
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
    /// (in order) instead of reading the fonts. Ask for them with `Atlas::update_since` and what
    /// this renderer holds (`atlas_held`), which gives a renderer made again, or one last given
    /// another atlas, the atlas whole. An update of another atlas than this renderer's that isn't
    /// whole can't make its texture whole, so it is left out and the texture dropped: the
    /// frame's glyphs aren't drawn (its other shapes are) until the atlas comes whole.
    pub fn prepare_with_updates(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, updates: &[crate::text::AtlasUpdate], out: &FrameOutput, screen_px: [u32; 2], ppp: f32) {
        self.apply_atlas_updates(device, queue, updates);
        self.prepare_frame(device, queue, out, screen_px, ppp);
    }

    /// Applies atlas `updates` (as `prepare_with_updates` does) without preparing a frame: for
    /// renderers sharing this one's atlas (`share_atlas`), once for them all.
    pub fn apply_atlas_updates(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, updates: &[crate::text::AtlasUpdate]) {
        let most = device.limits().max_texture_dimension_2d;
        for u in updates {
            // (An atlas this GPU can't hold is left out, never asked of it)
            if u.size == 0 || u.size > most {
                continue;
            }
            let key = AtlasKey { id: u.atlas, size: u.size, generation: u.generation };
            match apply_update(self.atlas_key().zip(self.atlas_seen()), u) {
                Apply::Drop => {
                    *self.atlas.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    continue;
                }
                Apply::Write { create, seen } => {
                    if create {
                        self.create_atlas(device, key);
                    }
                    if let Some(a) = self.atlas.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                        a.seen = seen;
                    }
                }
            }
            if let Some([w, h]) = region_written(u) {
                let guard = self.atlas.lock().unwrap_or_else(|e| e.into_inner());
                let Some(a) = guard.as_ref() else { continue };
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &a.texture, mip_level: 0, origin: wgpu::Origin3d { x: u.region[0], y: u.region[1], z: 0 }, aspect: wgpu::TextureAspect::All },
                    &u.data,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
                    wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
            }
        }
    }

    /// Draws with `with`'s glyph atlas texture from now on, the two sharing one (pages of a
    /// book drawn from one `Fonts`: each with an atlas of its own, every new glyph was written to
    /// every page's, 2026-12-06). Updates applied to either reach both; apply each once (see
    /// `apply_atlas_updates`).
    pub fn share_atlas(&mut self, with: &UiRenderer) {
        self.atlas = Arc::clone(&with.atlas);
    }

    /// Whether this renderer draws with the same atlas texture as `other` (see `share_atlas`).
    pub fn shares_atlas_with(&self, other: &UiRenderer) -> bool {
        Arc::ptr_eq(&self.atlas, &other.atlas)
    }

    fn atlas_seen(&self) -> Option<u64> {
        self.atlas.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|a| a.seen)
    }

    /// What this renderer's atlas texture holds (None: none yet), for `Atlas::update_since`.
    pub fn atlas_held(&self) -> Option<crate::text::AtlasHeld> {
        self.atlas.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|a| crate::text::AtlasHeld { atlas: a.of.id, size: a.of.size, generation: a.of.generation, seen: a.seen })
    }

    /// Which atlas the texture holds, if there is one yet.
    fn atlas_key(&self) -> Option<AtlasKey> {
        self.atlas.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|a| a.of)
    }

    fn create_atlas(&mut self, device: &wgpu::Device, of: AtlasKey) {
        let size = of.size;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FabricUI glyph atlas"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        let bind_group = self.texture_bind_group(device, &view);
        *self.atlas.lock().unwrap_or_else(|e| e.into_inner()) = Some(AtlasTexture { texture, bind_group, of, seen: 0 });
    }

    fn upload_atlas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, fonts: &mut Fonts) {
        let atlas = fonts.atlas_mut();
        let key = AtlasKey::of(atlas);
        let (seen, region) = to_upload(self.atlas_key().zip(self.atlas_seen()), key, atlas);
        if self.atlas_key() != Some(key) {
            self.create_atlas(device, key);
        }
        let mut guard = self.atlas.lock().unwrap_or_else(|e| e.into_inner());
        let Some(a) = guard.as_mut() else { return };
        a.seen = seen;
        if let Some(r) = region {
            Self::write_region(queue, &a.texture, atlas.pixels(), atlas.size(), r);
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_vertex_buffer(0, self.quads.slice(..));
        let bounds = [self.screen_px[0].min(target_px[0]), self.screen_px[1].min(target_px[1])];
        let atlas = self.atlas.lock().unwrap_or_else(|e| e.into_inner());
        for c in &self.cmds {
            let Some([x, y, w, h]) = scissor(c.clip, self.ppp, bounds) else { continue };
            let bg = if c.texture == TextureId::FONT { Some(atlas.as_ref().map_or(&self.blank, |a| &a.bind_group)) } else { self.textures.get(&c.texture.0) };
            let Some(bg) = bg else { continue };
            let Some(quads) = drawn(&c.quads, self.quad_count) else { continue };
            pass.set_bind_group(1, bg, &[]);
            pass.set_scissor_rect(x, y, w, h);
            pass.draw(0..6, quads);
        }
    }
}

/// What a texture holding `had` (the atlas it was made for, and the change number it has
/// everything up to) uploads of `atlas`, whose key is `key`: the change number it then has, and
/// the area to upload. Another atlas than the one uploaded (grown, emptied, or another `Fonts`'s)
/// goes up whole; the same one, whatever changed since this texture last took it.
pub(crate) fn to_upload(had: Option<(AtlasKey, u64)>, key: AtlasKey, atlas: &mut crate::text::Atlas) -> (u64, Option<[u32; 4]>) {
    match had {
        Some((of, seen)) if of == key => atlas.changed_since(seen),
        _ => {
            let (now, _) = atlas.changed_since(u64::MAX);
            (now, Some([0, 0, key.size, key.size]))
        }
    }
}

/// What a renderer does with update `u` when its texture holds `had` (the atlas it was made for,
/// and the change number it has everything up to).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Apply {
    /// Writes the update's area, into a new texture when `create`, and then has `seen`.
    Write { create: bool, seen: u64 },
    /// Drops the texture: the update is of another atlas and not whole.
    Drop,
}

pub(crate) fn apply_update(had: Option<(AtlasKey, u64)>, u: &crate::text::AtlasUpdate) -> Apply {
    let key = AtlasKey { id: u.atlas, size: u.size, generation: u.generation };
    match had {
        // Of the same atlas: it has what it had and this area. Only one that starts where the
        // texture is up to moves it on: after a gap, it is behind still
        Some((of, seen)) if of == key => Apply::Write { create: false, seen: if u.since <= seen || u.is_whole() { seen.max(u.seen) } else { seen } },
        _ if u.is_whole() => Apply::Write { create: true, seen: u.seen },
        _ => Apply::Drop,
    }
}

/// The width and height of the area update `u` writes, when it writes one: an area inside its
/// atlas, with the texels for it. None for an update that writes nothing, and for one changed by
/// hand into what can't be (an area that ends before it starts or reaches past the atlas, or
/// fewer texels than it needs), which a GPU stops the program for.
pub(crate) fn region_written(u: &crate::text::AtlasUpdate) -> Option<[u32; 2]> {
    let [x0, y0, x1, y1] = u.region;
    let (w, h) = (x1.checked_sub(x0)?, y1.checked_sub(y0)?);
    let fits = w > 0 && h > 0 && x1 <= u.size && y1 <= u.size && u.data.len() as u64 >= u64::from(w) * u64::from(h) * 4;
    fits.then_some([w, h])
}

/// Whether a loaded image can be drawn on a device whose textures go up to `most` pixels a
/// side: it has a width and height, both fit, and it has the bytes its size needs (image data
/// made by hand can have fewer). Sides past u32's reach are counted with checks, since their
/// bytes overflowed counting them (2026-12-03).
pub(crate) fn image_fits(image: &ImageData, most: u32) -> bool {
    let fits = image.width <= most && image.height <= most && image.width > 0 && image.height > 0;
    let need = u64::from(image.width).checked_mul(u64::from(image.height)).and_then(|n| n.checked_mul(4));
    fits && need.is_some_and(|need| (image.rgba.len() as u64) >= need)
}

/// How many quads the buffer holds for a frame of `needed`, from `current`: room for them all
/// (the next power of two, so it seldom grows), but never past `max_bytes`, the most a buffer on
/// the device may be.
fn quad_capacity(current: u64, needed: u64, max_bytes: u64) -> u64 {
    let most = (max_bytes / std::mem::size_of::<Quad>() as u64).max(1);
    if needed <= current {
        return current.min(most);
    }
    needed.checked_next_power_of_two().unwrap_or(u64::MAX).min(most)
}

/// The part of a command's `quads` that's in the buffer, which holds `count`.
pub(crate) fn drawn(quads: &std::ops::Range<u32>, count: u32) -> Option<std::ops::Range<u32>> {
    let r = quads.start.min(count)..quads.end.min(count);
    (!r.is_empty()).then_some(r)
}

/// The scissor rect (x, y, width, height in pixels) for a clip rect in UI points, kept inside a
/// target `bounds` pixels in size; None when nothing of it is inside.
pub(crate) fn scissor(clip: Rect, ppp: f32, bounds: [u32; 2]) -> Option<[u32; 4]> {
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

    /// The shader is read and checked as a device reads it, with no device: every kind's case in it is valid WGSL.
    #[test]
    fn the_shader_is_valid_and_draws_every_kind() {
        use wgpu::naga;
        let source = include_str!("ui.wgsl");
        let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
        for k in [crate::paint::kind::TEXTURE, crate::paint::kind::GRADIENT, crate::paint::kind::GLOW] {
            assert!(source.contains(&format!("case {k}u:")), "kind {k}");
        }
    }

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

    #[test]
    fn the_quad_buffer_grows_to_fit_but_never_past_the_devices_largest() {
        let quad = std::mem::size_of::<Quad>() as u64;
        let max = 256 << 20;
        assert_eq!(quad_capacity(4096, 100, max), 4096, "room enough already");
        assert_eq!(quad_capacity(4096, 5000, max), 8192);
        // More than the largest buffer holds (4.3 million glyphs): as many as it does
        assert_eq!(quad_capacity(4096, 4_300_001, max), max / quad);
        assert!(quad_capacity(4096, 4_300_001, max) * quad <= max);
        assert_eq!(quad_capacity(4096, u64::MAX, max), max / quad);
        // A device whose largest is smaller than the starting buffer
        assert_eq!(quad_capacity(4096, 10, 1024 * quad), 1024);
    }

    #[test]
    fn renderers_sharing_one_fonts_each_upload_what_changed_since_their_own_last_upload() {
        let mut fonts = crate::text::test_fonts();
        let key = AtlasKey::of(fonts.atlas());
        let size = key.size;
        // Two new textures take the atlas whole
        let (a_seen, a_area) = to_upload(None, key, fonts.atlas_mut());
        let (b_seen, b_area) = to_upload(None, key, fonts.atlas_mut());
        assert_eq!((a_area, b_area), (Some([0, 0, size, size]), Some([0, 0, size, size])));
        assert_eq!(to_upload(Some((key, a_seen)), key, fonts.atlas_mut()).1, None, "nothing new");
        // A glyph is added; the first renderer uploads it, then the second still does
        let icon = fonts.add_image(5, 3, &[255; 5 * 3 * 4]).unwrap();
        let (a_seen, area) = to_upload(Some((key, a_seen)), key, fonts.atlas_mut());
        assert_eq!(area, Some(icon));
        let (_, area) = to_upload(Some((key, b_seen)), key, fonts.atlas_mut());
        assert_eq!(area, Some(icon), "the first renderer's upload doesn't take it from the second");
        assert_eq!(to_upload(Some((key, a_seen)), key, fonts.atlas_mut()).1, None);
        // A texture of another atlas (another `Fonts`'s) takes this one whole
        let other = AtlasKey::of(crate::text::test_fonts().atlas());
        assert_eq!(to_upload(Some((other, a_seen)), key, fonts.atlas_mut()).1, Some([0, 0, size, size]));
    }

    #[test]
    fn an_update_writes_only_an_area_inside_its_atlas_that_it_has_the_texels_for() {
        let mut fonts = crate::text::test_fonts();
        let whole = fonts.atlas_mut().update_since(None).unwrap();
        assert_eq!(region_written(&whole), Some([whole.size, whole.size]));
        let changed = |f: fn(&mut crate::text::AtlasUpdate)| {
            let mut u = whole.clone();
            f(&mut u);
            region_written(&u)
        };
        assert_eq!(changed(|u| u.region = [8, 0, 4, 4]), None, "ends before it starts");
        assert_eq!(changed(|u| u.region[2] = u.size + 1), None, "past the atlas");
        assert_eq!(changed(|u| u.data.truncate(16)), None, "fewer texels than its area");
        assert_eq!(changed(|u| u.region = [4, 4, 4, 9]), None, "no area");
        assert_eq!(changed(|u| u.region = [4, 4, 6, 9]), Some([2, 5]));
    }

    #[test]
    fn only_the_quads_in_the_buffer_are_drawn() {
        assert_eq!(drawn(&(10..20), 100), Some(10..20));
        assert_eq!(drawn(&(90..120), 100), Some(90..100));
        assert_eq!(drawn(&(100..120), 100), None);
        assert_eq!(drawn(&(5..5), 100), None);
    }

    #[test]
    fn an_update_for_another_atlas_is_applied_only_whole() {
        let mut fonts = crate::text::test_fonts();
        let whole = fonts.atlas_mut().update_since(None).unwrap();
        let key = AtlasKey { id: whole.atlas, size: whole.size, generation: whole.generation };
        // A new texture takes the atlas whole, and nothing less
        assert_eq!(apply_update(None, &whole), Apply::Write { create: true, seen: whole.seen });
        fonts.add_image(5, 3, &[255; 5 * 3 * 4]).unwrap();
        let glyph = fonts.atlas_mut().update_since(Some(whole.held())).unwrap();
        assert_eq!(apply_update(None, &glyph), Apply::Drop, "a part of an atlas it has none of");
        // The same atlas: its area, and then it has that
        assert_eq!(apply_update(Some((key, whole.seen)), &glyph), Apply::Write { create: false, seen: glyph.seen });
        // A texture behind what the update starts from writes it, but is still behind
        assert_eq!(apply_update(Some((key, 0)), &glyph), Apply::Write { create: false, seen: 0 });
        // A texture of another `Fonts`'s atlas: dropped, not drawn from with these places
        let other = crate::text::test_fonts().atlas_mut().update_since(None).unwrap();
        let theirs = AtlasKey { id: other.atlas, size: other.size, generation: other.generation };
        assert_eq!(apply_update(Some((theirs, other.seen)), &glyph), Apply::Drop);
        assert_eq!(apply_update(Some((theirs, other.seen)), &whole), Apply::Write { create: true, seen: whole.seen });
    }
}
