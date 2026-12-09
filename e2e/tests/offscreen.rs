//! What the offscreen renderer's unit tests (src/offscreen.rs) check with the software renderer,
//! checked again on this computer's GPU with wgpu: sizes, layers drawn over each other, glyphs
//! added since a renderer last drew, an atlas shared between renderers and prepared on another
//! thread, images drawn until freed, images too large drawing nothing, colours blended as a
//! browser blends them, and textures of the app's own never dropped. A computer with no GPU
//! adapter fails them.

use fabric_ui::offscreen::Layer;
use fabric_ui::software::SoftwareRenderer;
use fabric_ui::{Color, Context, FrameOutput, FrameRenderer, Fonts, ImageData, ImageFormat, OffscreenError, OffscreenRenderer, Rect, TextureId, UiInput, UiRenderer, vec2};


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
    let bytes = fabric_ui::remote::FrameEncoder::new().encode(&out, &mut ctx.fonts, [80.0, 40.0], 1.0).expect("a frame");
    let mut decoder = fabric_ui::remote::FrameDecoder::new();
    let decoded = decoder.decode(&bytes).expect("read back");
    let mut elsewhere = renderer([80, 40], ImageFormat::Rgba8);
    let there = elsewhere.render_with_updates(&decoded.atlas_updates, decoded.output, 1.0, Color::BLACK).expect("drawn");
    assert_eq!(drawn_bounds(there, 80), drawn_bounds(&here, 80));
    assert!(drawn_bounds(there, 80).0 < 80, "the text is drawn");
}



/// A renderer on this computer's GPU: there must be one.
fn renderer(size: [u32; 2], format: ImageFormat) -> OffscreenRenderer {
    OffscreenRenderer::headless(size, format).expect("a GPU adapter and device to draw with")
}

/// One blue pixel as a texture of the app's own, registered with layer 0's renderer.
fn register_blue(image: &mut OffscreenRenderer) -> TextureId {
    let (device, queue) = (image.device().clone(), image.queue().clone());
    let blue = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(blue.as_image_copy(), &[0, 0, 255, 255], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) }, wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 });
    image.renderer(0).register_texture(&device, &blue.create_view(&Default::default()))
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
fn render_threaded(image: &mut OffscreenRenderer, fonts: &mut Fonts, out: &FrameOutput) -> Vec<u8> {
    let (device, queue, size) = (image.device().clone(), image.queue().clone(), image.size());
    let renderer = image.renderer(0);
    let updates: Vec<_> = fonts.atlas_mut().update_since(renderer.atlas_held()).into_iter().collect();
    renderer.prepare_with_updates(&device, &queue, &updates, out, size, 1.0);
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
    let (device, queue, size) = (image.device().clone(), image.queue().clone(), image.size());
    let mut ctx = Context::new();
    let mut holder = UiRenderer::new(&device, image.format().texture_format());
    image.renderer(0).share_atlas(&holder);
    assert!(image.renderer(0).shares_atlas_with(&holder));
    for text in ["Save", "Save Q"] {
        let out = button(&mut ctx, text);
        let updates: Vec<_> = ctx.fonts.atlas_mut().update_since(holder.atlas_held()).into_iter().collect();
        holder.apply_atlas_updates(&device, &queue, &updates);
        image.renderer(0).prepare_with_updates(&device, &queue, &[], &out, size, 1.0);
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
    *image.renderer(0) = UiRenderer::new(image.device(), image.format().texture_format());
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
    let first = std::mem::replace(&mut ctx.fonts, Fonts::new());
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
    let blue_at = |image: &mut OffscreenRenderer, ctx: &mut Context| {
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
    let blue_at = |image: &mut OffscreenRenderer, ctx: &mut Context, id: TextureId| {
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
    let frame = |image: &mut OffscreenRenderer, ctx: &mut Context, data: Option<ImageData>| {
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
    let id = register_blue(&mut image);
    assert!(id.0 < fabric_ui::LOADED_IMAGE_IDS);
    let mut ctx = Context::new();
    let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
    let mut frame = |image: &mut OffscreenRenderer, red_over_it: bool| {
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
    let id = register_blue(&mut image);
    let mut ctx = Context::new();
    let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(80.0, 40.0));
    let out = ctx.run(UiInput::default(), screen, |ui| {
        ui.paint_rect(Rect::from_min_size(vec2(0.0, 0.0), vec2(40.0, 40.0)), Color::rgb(1.0, 0.0, 0.0), 0.0);
        ui.paint_image(id, Rect::from_min_size(vec2(40.0, 0.0), vec2(40.0, 40.0)), Color::WHITE);
    });
    // No atlas changes given (they went to another renderer)
    let (device, queue) = (image.device().clone(), image.queue().clone());
    image.renderer(0).prepare_with_updates(&device, &queue, &[], &out, [80, 40], 1.0);
    let pixels = image.paint_prepared(1, Color::BLACK).unwrap();
    let at = |x: usize| &pixels[(20 * 80 + x) * 4..(20 * 80 + x) * 4 + 4];
    assert!(at(10)[0] > 200 && at(10)[2] < 50, "the rectangle was drawn");
    assert!(at(70)[2] > 200 && at(70)[0] < 50, "the image was drawn");
}

/// The GPU and the software renderer draw a frame of widgets, text and an image alike: the same
/// places drawn, and nearly every pixel within a few levels (they differ only in rounding and
/// anti-aliasing at edges).
#[test]
fn the_software_renderer_draws_as_the_gpu_does() {
    let mut ctx = Context::new();
    let id = ctx.load_image(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
    let screen = Rect::from_min_size(vec2(0.0, 0.0), vec2(160.0, 80.0));
    let draw = |ctx: &mut Context| {
        ctx.run(UiInput::default(), screen, |ui| {
            ui.button("Save");
            ui.label("Wolf and fox");
            ui.paint_rect(Rect::from_min_size(vec2(100.0, 10.0), vec2(40.0, 20.0)), Color::rgb(0.2, 0.6, 0.9).alpha(0.5), 6.0);
            ui.paint_image(id, Rect::from_min_size(vec2(100.0, 40.0), vec2(40.0, 30.0)), Color::WHITE);
        })
    };
    let mut gpu = renderer([160, 80], ImageFormat::Rgba8);
    let mut cpu = SoftwareRenderer::new([160, 80], ImageFormat::Rgba8);
    // (Twice, so glyphs the atlas took in on the first frame are drawn)
    let out = draw(&mut ctx);
    gpu.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap();
    let out = draw(&mut ctx);
    let on_gpu = gpu.render(&mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap().to_vec();
    let on_cpu = FrameRenderer::render(&mut cpu, &mut ctx.fonts, &out, 1.0, Color::BLACK).unwrap().to_vec();
    assert_eq!(on_gpu.len(), on_cpu.len());
    let close = on_gpu.chunks(4).zip(on_cpu.chunks(4)).filter(|(g, c)| g.iter().zip(c.iter()).all(|(a, b)| a.abs_diff(*b) <= 8)).count();
    assert!(close * 100 >= (160 * 80) * 97, "{close} of {} pixels alike", 160 * 80);
    let (g, c) = (drawn_bounds(&on_gpu, 160), drawn_bounds(&on_cpu, 160));
    for (a, b) in [(g.0, c.0), (g.1, c.1), (g.2, c.2), (g.3, c.3)] {
        assert!(a.abs_diff(b) <= 1, "drawn in the same places: {g:?} and {c:?}");
    }
}
