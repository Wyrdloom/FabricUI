// FabricUI: every widget is drawn as instanced quads. `kind` picks what a quad draws
// (see paint.rs `kind`). Positions are in UI points; colours are sRGB values, converted to
// linear when the target is an sRGB format.

struct Uniforms {
    screen: vec2<f32>,    // UI size in points
    atlas: vec2<f32>,     // glyph atlas size in pixels
    ppp: f32,             // pixels per point
    srgb_target: f32,     // 1 = convert colours to linear
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var samp: sampler;
@group(1) @binding(0) var tex: texture_2d<f32>;

struct QuadIn {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) radius_border: vec2<f32>,
    @location(4) kind: u32,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,                       // from the quad's centre, in points
    @location(1) @interpolate(flat) half_size: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) @interpolate(flat) radius_border: vec2<f32>,
    @location(5) @interpolate(flat) kind: u32,
    @location(6) t: vec2<f32>,                           // 0..1 across the quad
    @location(7) @interpolate(flat) uv0: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, q: QuadIn) -> VOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0)
    );
    let c = corners[vi];
    var p = mix(q.rect.xy, q.rect.zw, c);
    if q.kind == 7u {
        // Four corners round in order: the first two in rect, the last two in uv
        p = mix(mix(q.rect.xy, q.rect.zw, c.x), mix(q.uv.zw, q.uv.xy, c.x), c.y);
    }
    var o: VOut;
    o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
    o.half_size = (q.rect.zw - q.rect.xy) * 0.5;
    o.local = (c - 0.5) * (q.rect.zw - q.rect.xy);
    o.uv = mix(q.uv.xy, q.uv.zw, c);
    o.color = q.color;
    o.radius_border = q.radius_border;
    o.kind = q.kind;
    o.t = c;
    o.uv0 = q.uv.x;
    return o;
}

fn rounded_box(p: vec2<f32>, half_size: vec2<f32>, r: f32) -> f32 {
    let rr = min(r, min(half_size.x, half_size.y));
    let q = abs(p) - half_size + rr;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}

fn hsv(h: f32, s: f32, v: f32) -> vec3<f32> {
    let k = (vec3<f32>(5.0, 3.0, 1.0) + h * 6.0) % vec3<f32>(6.0);
    return v - v * s * clamp(min(k, 4.0 - k), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

/// Coverage of a rounded box (or its outline), anti-aliased over one screen pixel.
fn box_alpha(in: VOut) -> f32 {
    let d = rounded_box(in.local, in.half_size, in.radius_border.x) * u.ppp;
    var a = clamp(0.5 - d, 0.0, 1.0);
    if in.radius_border.y > 0.0 {
        a *= clamp(0.5 + d + in.radius_border.y * u.ppp, 0.0, 1.0);
    }
    return a;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    var c = in.color;
    switch in.kind {
        case 1u: { // glyph
            c.a *= textureSample(tex, samp, in.uv / u.atlas).a;
        }
        case 8u: { // colour glyph
            let t = textureSample(tex, samp, in.uv / u.atlas);
            c = vec4<f32>(t.rgb, t.a * c.a);
        }
        case 2u: { // saturation / value square for hue c.r
            c = vec4<f32>(hsv(in.color.r, in.t.x, 1.0 - in.t.y), box_alpha(in));
        }
        case 3u: { // hue bar
            c = vec4<f32>(hsv(in.t.y, 1.0, 1.0), box_alpha(in));
        }
        case 4u: { // image
            c *= textureSample(tex, samp, in.uv);
            c.a *= box_alpha(in);
        }
        case 5u: { // checkerboard
            let cell = floor(in.local / 6.0);
            let odd = (i32(cell.x) + i32(cell.y)) & 1;
            let g = select(0.75, 0.5, odd == 1);
            c = vec4<f32>(g, g, g, box_alpha(in));
        }
        case 6u: { // triangle pointing right (uv0 = 0), down (1), left (2) or up (3)
            var t = in.t;
            let dir = u32(round(in.uv0));
            if dir == 1u {
                t = vec2<f32>(in.t.y, in.t.x);
            } else if dir == 2u {
                t = vec2<f32>(1.0 - in.t.x, in.t.y);
            } else if dir == 3u {
                t = vec2<f32>(1.0 - in.t.y, in.t.x);
            }
            // Inside when x <= 1 - 2|y - 0.5|
            let e = (1.0 - 2.0 * abs(t.y - 0.5)) - t.x;
            let w = max(fwidth(e), 1e-4);
            c.a *= clamp(e / w + 0.5, 0.0, 1.0);
        }
        case 7u: { // four corners: solid
        }
        default: { // rounded rectangle
            c.a *= box_alpha(in);
        }
    }
    if u.srgb_target > 0.5 {
        c = vec4<f32>(srgb_to_linear(c.rgb), c.a);
    }
    return c;
}
