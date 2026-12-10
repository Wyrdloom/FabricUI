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
    @location(5) extra: u32,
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
    @location(8) @interpolate(flat) uv4: vec4<f32>,      // the quad's uv as given
    @location(9) @interpolate(flat) extra: u32,          // a gradient's end colour, as four bytes
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, q: QuadIn) -> VOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0)
    );
    let c = corners[vi];
    var p = mix(q.rect.xy, q.rect.zw, c);
    if (q.kind == 1u || q.kind == 8u) && q.radius_border.x != 0.0 {
        // A glyph of turned text: turned by `radius` (radians, clockwise) round its centre
        let mid = (q.rect.xy + q.rect.zw) * 0.5;
        let a = q.radius_border.x;
        let d = p - mid;
        p = mid + vec2<f32>(d.x * cos(a) - d.y * sin(a), d.x * sin(a) + d.y * cos(a));
    }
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
    o.uv4 = q.uv;
    o.extra = q.extra;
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

/// A box with a radius for each corner (top left, top right, bottom right, bottom left); a
/// negative radius cuts its corner off straight.
fn corner_box(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> f32 {
    let r = select(select(radii.w, radii.z, p.x > 0.0), select(radii.x, radii.y, p.x > 0.0), p.y < 0.0);
    let m = min(half_size.x, half_size.y);
    if r >= 0.0 {
        return rounded_box(p, half_size, min(r, m));
    }
    let c = min(-r, m);
    let q = abs(p) - half_size;
    let square = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0);
    let cut = (abs(p.x) + abs(p.y) - (half_size.x + half_size.y - c)) * 0.70710678;
    return max(square, cut);
}

/// Coverage of a line `w` points wide at distance `d` points from its middle.
fn line_cov(d: f32, w: f32) -> f32 {
    return clamp((w * 0.5 - d) * u.ppp + 0.5, 0.0, 1.0);
}

/// Coverage inside a shape at signed distance `d` points (negative inside).
fn fill_cov(d: f32) -> f32 {
    return clamp(0.5 - d * u.ppp, 0.0, 1.0);
}

fn hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

/// `p` within a tile `size` big, from 0 to `size`.
fn tile(p: vec2<f32>, size: vec2<f32>) -> vec2<f32> {
    return p - floor(p / size) * size;
}

fn seg(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h);
}

/// Distance across lines repeating every `period` points along a coordinate.
fn repeat_d(v: f32, period: f32) -> f32 {
    let m = v - floor(v / period) * period;
    return min(m, period - m);
}

/// Where `p` is in its hexagon of a pointy-topped grid `size` points across: the offset from
/// its centre in units of `size`, whose edges are 0.5 from it.
fn hex_cell(p: vec2<f32>, size: f32) -> vec2<f32> {
    let s = vec2<f32>(1.0, 1.7320508);
    let uv = p / size;
    let a = uv - floor(uv / s) * s - s * 0.5;
    let b = (uv - s * 0.5) - floor((uv - s * 0.5) / s) * s - s * 0.5;
    return select(b, a, dot(a, a) < dot(b, b));
}

fn hex_edge(gv: vec2<f32>) -> f32 {
    let g = abs(gv);
    return 0.5 - max(dot(g, normalize(vec2<f32>(1.0, 1.7320508))), g.x);
}

/// How much of pattern `n` (a `Texture`, in theme.rs's order) covers point `p` (in points,
/// across the window), times its strength: more than 1 is fine, it's clamped after. With
/// `piece.y` > 0, only the pieces of a pattern in several colours (confetti) in colour
/// `piece.x` of `piece.y`.
fn pattern(n: u32, p: vec2<f32>, piece: vec2<f32>) -> f32 {
    switch n {
        case 0u: { // noise
            return hash(floor(p / 1.5)) * 1.6;
        }
        case 1u: { // grid
            return line_cov(min(repeat_d(p.x, 28.0), repeat_d(p.y, 28.0)), 1.0);
        }
        case 2u: { // blueprint: lines every 96 points, fainter ones every 24
            let major = line_cov(min(repeat_d(p.x, 96.0), repeat_d(p.y, 96.0)), 1.2) * 2.0;
            let minor = line_cov(min(repeat_d(p.x, 24.0), repeat_d(p.y, 24.0)), 0.6);
            return max(major, minor);
        }
        case 3u: { // dots
            return fill_cov(length(tile(p, vec2<f32>(18.0)) - 9.0) - 1.3) * 1.5;
        }
        case 4u: { // halftone
            let q = tile(p, vec2<f32>(14.0));
            return fill_cov(min(length(q - 3.5), length(q - 10.5)) - 2.2) * 1.3;
        }
        case 5u: { // iso: hexagons with a Y in each, as cubes
            let g = hex_cell(p, 46.0);
            var d = hex_edge(g) * 46.0;
            let ends = array<vec2<f32>, 3>(vec2<f32>(-0.5, -0.2887), vec2<f32>(0.5, -0.2887), vec2<f32>(0.0, 0.5774));
            for (var i = 0; i < 3; i++) {
                d = min(d, seg(g, vec2<f32>(0.0), ends[i]) * 46.0);
            }
            return line_cov(d, 1.0);
        }
        case 6u: { // hatch
            return line_cov(repeat_d(p.x + p.y, 8.0) * 0.70710678, 0.8) * 1.2;
        }
        case 7u: { // stripes
            return line_cov(repeat_d(p.x + p.y, 28.0) * 0.70710678, 6.0);
        }
        case 8u: { // scan lines
            return line_cov(abs(tile(p, vec2<f32>(4.0)).y - 0.5), 1.0) * 1.4;
        }
        case 9u: { // waves
            let y = tile(p, vec2<f32>(60.0, 20.0)).y - 10.0 + 6.0 * sin(p.x * 6.2831853 / 60.0);
            return line_cov(abs(y), 1.2) * 1.5;
        }
        case 10u: { // dunes
            let y = tile(p, vec2<f32>(160.0, 24.0)).y - 12.0 + 4.0 * sin(p.x * 6.2831853 / 160.0 + floor(p.y / 24.0));
            return line_cov(abs(y), 1.0) * 1.3;
        }
        case 11u: { // wood grain
            let row = floor(p.y / 11.0);
            let y = tile(p, vec2<f32>(200.0, 11.0)).y - 5.5 + 2.0 * sin(p.x * 6.2831853 / 200.0 + row * 1.7);
            return line_cov(abs(y), 0.8) * 1.3;
        }
        case 12u: { // contour lines
            let q = tile(p, vec2<f32>(160.0)) - vec2<f32>(80.0, 74.0);
            let wobble = 4.0 * sin(atan2(q.y, q.x) * 3.0);
            let l = length(q);
            return line_cov(min(abs(l - 44.0 - wobble), abs(l - 26.0 - wobble * 0.6)), 1.0) * 1.3;
        }
        case 13u: { // circuit traces: every trace leaving a tile's edge enters the next tile at the same
                     // place, so they run on unbroken (2026-12-05: they ended at the edges, in steps)
            let q = tile(p, vec2<f32>(80.0));
            // Two traces across, each jogging and coming back to its height at the edges
            var d = seg(q, vec2<f32>(0.0, 20.0), vec2<f32>(24.0, 20.0));
            d = min(d, seg(q, vec2<f32>(24.0, 20.0), vec2<f32>(36.0, 32.0)));
            d = min(d, seg(q, vec2<f32>(36.0, 32.0), vec2<f32>(66.0, 32.0)));
            d = min(d, seg(q, vec2<f32>(66.0, 32.0), vec2<f32>(78.0, 20.0)));
            d = min(d, seg(q, vec2<f32>(78.0, 20.0), vec2<f32>(80.0, 20.0)));
            d = min(d, seg(q, vec2<f32>(0.0, 70.0), vec2<f32>(40.0, 70.0)));
            d = min(d, seg(q, vec2<f32>(40.0, 70.0), vec2<f32>(50.0, 60.0)));
            d = min(d, seg(q, vec2<f32>(50.0, 60.0), vec2<f32>(70.0, 60.0)));
            d = min(d, seg(q, vec2<f32>(70.0, 60.0), vec2<f32>(80.0, 70.0)));
            // A branch off each, ending in a pad inside the tile
            d = min(d, seg(q, vec2<f32>(56.0, 32.0), vec2<f32>(56.0, 45.5)));
            d = min(d, abs(length(q - vec2<f32>(56.0, 48.0)) - 2.5));
            d = min(d, seg(q, vec2<f32>(20.0, 70.0), vec2<f32>(20.0, 56.5)));
            d = min(d, abs(length(q - vec2<f32>(20.0, 54.0)) - 2.5));
            return line_cov(d, 1.2) * 1.4;
        }
        case 14u: { // stars
            let cell = floor(p / 30.0);
            let h = hash(cell);
            if h > 0.35 {
                return 0.0;
            }
            let at = vec2<f32>(hash(cell + 7.1), hash(cell + 3.3)) * 24.0 + 3.0;
            return fill_cov(length(tile(p, vec2<f32>(30.0)) - at) - (0.5 + 0.7 * hash(cell + 1.9))) * 5.0;
        }
        case 15u: { // bubbles
            let cell = floor(p / 40.0);
            if hash(cell) > 0.5 {
                return 0.0;
            }
            let r = 3.0 + 7.0 * hash(cell + 2.3);
            let at = vec2<f32>(hash(cell + 5.7), hash(cell + 9.1)) * (38.0 - 2.0 * r) + r + 1.0;
            return line_cov(abs(length(tile(p, vec2<f32>(40.0)) - at) - r), 1.0) * 1.6;
        }
        case 16u, 17u: { // leaves (two arcs meeting), petals (ellipses), each turned its own way
            let size = select(45.0, 50.0, n == 17u);
            let cell = floor(p / size);
            if hash(cell) > 0.55 {
                return 0.0;
            }
            let a = hash(cell + 4.4) * 6.2831853;
            var q = tile(p, vec2<f32>(size)) - size * 0.5;
            q = vec2<f32>(q.x * cos(a) + q.y * sin(a), q.y * cos(a) - q.x * sin(a));
            if n == 16u {
                let d = max(length(q - vec2<f32>(0.0, 7.0)) - 11.0, length(q + vec2<f32>(0.0, 7.0)) - 11.0);
                return fill_cov(d) * 1.1;
            }
            let d = (length(q / vec2<f32>(7.0, 3.5)) - 1.0) * 3.5;
            return fill_cov(d) * 1.1;
        }
        case 18u: { // confetti: short bars and dots
            let cell = floor(p / 40.0);
            let h = hash(cell);
            if h > 0.45 {
                return 0.0;
            }
            // Each piece in one of the colours
            if piece.y > 0.0 && floor(hash(cell + 5.5) * piece.y) != piece.x {
                return 0.0;
            }
            var q = tile(p, vec2<f32>(40.0)) - 20.0;
            if h < 0.15 {
                return fill_cov(length(q) - 2.5) * 5.0;
            }
            let a = hash(cell + 2.2) * 3.1415927;
            q = vec2<f32>(q.x * cos(a) + q.y * sin(a), q.y * cos(a) - q.x * sin(a));
            let b = abs(q) - vec2<f32>(4.0, 1.5);
            return fill_cov(max(b.x, b.y)) * 5.0;
        }
        case 19u: { // rain
            let cell = floor(p / vec2<f32>(40.0, 60.0));
            let q = tile(p, vec2<f32>(40.0, 60.0));
            let o = vec2<f32>(hash(cell) * 20.0, hash(cell + 3.0) * 30.0);
            var d = seg(q, o + vec2<f32>(8.0, 4.0), o + vec2<f32>(4.0, 16.0));
            d = min(d, seg(q, vec2<f32>(28.0, 26.0), vec2<f32>(24.0, 38.0)));
            return line_cov(d, 1.0) * 1.6;
        }
        case 20u: { // craters
            let cell = floor(p / 70.0);
            if hash(cell) > 0.6 {
                return 0.0;
            }
            let r = 5.0 + 17.0 * hash(cell + 1.3);
            let at = vec2<f32>(hash(cell + 6.1), hash(cell + 8.7)) * (68.0 - 2.0 * r) + r + 1.0;
            return line_cov(abs(length(tile(p, vec2<f32>(70.0)) - at) - r), 1.0) * 1.5;
        }
        case 21u: { // streaks
            let cell = floor(p / 80.0);
            if hash(cell) > 0.4 {
                return 0.0;
            }
            let q = tile(p, vec2<f32>(80.0));
            let o = vec2<f32>(10.0 + hash(cell + 2.0) * 30.0, 40.0 + hash(cell + 5.0) * 30.0);
            return line_cov(seg(q, o, o + vec2<f32>(30.0, -18.0)), 1.0) * 1.5;
        }
        case 22u: { // tiles: diamonds
            let q = abs(tile(p, vec2<f32>(40.0)) - 20.0);
            return line_cov(abs(q.x + q.y - 18.0) * 0.70710678, 1.0) * 1.2;
        }
        case 23u: { // hexagons
            return line_cov(hex_edge(hex_cell(p, 42.0)) * 42.0, 1.0);
        }
        case 24u: { // ruled lines
            return line_cov(abs(tile(p, vec2<f32>(32.0)).y - 31.5), 1.0) * 1.6;
        }
        case 25u: { // triangles
            let q = tile(p, vec2<f32>(56.0, 48.0));
            var d = seg(q, vec2<f32>(0.0, 48.0), vec2<f32>(28.0, 0.0));
            d = min(d, seg(q, vec2<f32>(28.0, 0.0), vec2<f32>(56.0, 48.0)));
            d = min(d, abs(q.y - 48.0));
            d = min(d, q.y);
            return line_cov(d, 1.0);
        }
        default: {
            return 0.0;
        }
    }
}

/// `pattern` blurred as CSS's `blur(sigma)` blurs it: its coverage averaged round `p`, weighted
/// as a Gaussian of standard deviation `sigma` points, from samples spread evenly over a disc
/// out to two and a half of them.
fn blurred_pattern(n: u32, p: vec2<f32>, sigma: f32, piece: vec2<f32>) -> f32 {
    if sigma <= 0.0 {
        return clamp(pattern(n, p, piece), 0.0, 1.0);
    }
    let reach = sigma * 2.5;
    var sum = 0.0;
    var weights = 0.0;
    for (var i = 0; i < 24; i++) {
        let r = sqrt((f32(i) + 0.5) / 24.0) * reach;
        let a = f32(i) * 2.3999632;
        let w = exp(-(r * r) / (2.0 * sigma * sigma));
        sum += clamp(pattern(n, p + vec2<f32>(cos(a), sin(a)) * r, piece), 0.0, 1.0) * w;
        weights += w;
    }
    return sum / weights;
}

/// How far across a gradient at `degrees` (as CSS turns them) point `local` (from the centre of a
/// box `half_size` each way) is: 0 where it starts, 1 where it ends.
fn gradient_at(local: vec2<f32>, half_size: vec2<f32>, degrees: f32) -> f32 {
    let a = radians(degrees);
    let dir = vec2<f32>(sin(a), -cos(a));
    let span = abs(2.0 * half_size.x * sin(a)) + abs(2.0 * half_size.y * cos(a));
    return clamp(dot(local, dir) / max(span, 1e-4) + 0.5, 0.0, 1.0);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    var c = in.color;
    switch in.kind {
        case 1u: { // glyph
            // Coverage is blended in linear light, which leaves dark text on a light background
            // thin and faint: the darker the text, the more its edges are filled in (light text,
            // as on dark themes, is drawn as it was)
            let lum = dot(c.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            c.a *= pow(textureSample(tex, samp, in.uv / u.atlas).a, mix(0.6, 1.0, clamp(lum * 2.0, 0.0, 1.0)));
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
        case 9u, 10u: { // a box with a radius for each corner, filled or outlined (dashed: 10)
            let d = corner_box(in.local, in.half_size, in.uv4) * u.ppp;
            var a = clamp(0.5 - d, 0.0, 1.0);
            let w = in.radius_border.y;
            if w > 0.0 {
                a *= clamp(0.5 + d + w * u.ppp, 0.0, 1.0);
                if in.kind == 10u {
                    // Dashes along each side: measured along x near the top and bottom, y near
                    // the sides
                    let edge = in.half_size - abs(in.local);
                    let along = select(in.local.y, in.local.x, edge.y < edge.x);
                    a *= select(0.0, 1.0, (along + 1000.0) % 9.0 < 5.0);
                }
            }
            c.a *= a;
        }
        case 11u: { // soft shadow, fading over `border` each way across its edge
            let blur = max(in.radius_border.y, 0.5);
            let d = rounded_box(in.local, in.half_size - blur, in.radius_border.x);
            c.a *= clamp(0.5 - d / (2.0 * blur), 0.0, 1.0);
        }
        case 12u: { // a pattern across the window, blurred over uv.y, of the pieces in colour uv.z of uv.w
            c.a *= blurred_pattern(u32(round(in.uv0)), in.pos.xy / u.ppp, in.uv4.y, in.uv4.zw) * box_alpha(in);
        }
        case 13u: { // a box with a radius for each corner, filled with a gradient to `extra`'s colour,
                     // blended premultiplied, as CSS blends gradients
            let e = unpack4x8unorm(in.extra);
            let t = gradient_at(in.local, in.half_size, in.radius_border.x);
            let a = mix(c.a, e.a, t);
            let rgb = mix(c.rgb * c.a, e.rgb * e.a, t) / max(a, 1e-5);
            let d = corner_box(in.local, in.half_size, in.uv4) * u.ppp;
            c = vec4<f32>(rgb, a * clamp(0.5 - d, 0.0, 1.0));
        }
        case 14u: { // a soft light: the colour at uv.xy, fading to nothing at the ellipse of radii uv.zw
            let d = length((in.pos.xy / u.ppp - in.uv4.xy) / max(in.uv4.zw, vec2<f32>(1e-4)));
            c.a *= clamp(1.0 - d, 0.0, 1.0) * box_alpha(in);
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
