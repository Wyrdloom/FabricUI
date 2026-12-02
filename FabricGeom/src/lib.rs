//! # Fabric Geom
//!
//! Points, sizes, rectangles and colours, in UI points (logical pixels), shared by Fabric UI
//! and its text.

use std::ops::{Add, AddAssign, Mul, Sub};

#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

impl Vec2 {
    pub const ZERO: Vec2 = vec2(0.0, 0.0);

    pub fn max(self, o: Vec2) -> Vec2 {
        vec2(self.x.max(o.x), self.y.max(o.y))
    }
    pub fn min(self, o: Vec2) -> Vec2 {
        vec2(self.x.min(o.x), self.y.min(o.y))
    }
    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        vec2(self.x + o.x, self.y + o.y)
    }
}
impl AddAssign for Vec2 {
    fn add_assign(&mut self, o: Vec2) {
        self.x += o.x;
        self.y += o.y;
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        vec2(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        vec2(self.x * k, self.y * k)
    }
}

/// An axis-aligned rectangle: `min` is the top-left corner, `max` the bottom-right.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub const NOTHING: Rect = Rect { min: vec2(f32::INFINITY, f32::INFINITY), max: vec2(f32::NEG_INFINITY, f32::NEG_INFINITY) };
    pub const EVERYTHING: Rect = Rect { min: vec2(-f32::INFINITY, -f32::INFINITY), max: vec2(f32::INFINITY, f32::INFINITY) };

    pub fn from_min_size(min: Vec2, size: Vec2) -> Rect {
        Rect { min, max: min + size }
    }
    pub fn from_min_max(min: Vec2, max: Vec2) -> Rect {
        Rect { min, max }
    }
    pub fn width(&self) -> f32 {
        self.max.x - self.min.x
    }
    pub fn height(&self) -> f32 {
        self.max.y - self.min.y
    }
    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }
    pub fn center(&self) -> Vec2 {
        (self.min + self.max) * 0.5
    }
    pub fn contains(&self, p: Vec2) -> bool {
        p.x >= self.min.x && p.x < self.max.x && p.y >= self.min.y && p.y < self.max.y
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect { min: self.min.max(o.min), max: self.max.min(o.max) }
    }
    pub fn union(&self, o: &Rect) -> Rect {
        Rect { min: self.min.min(o.min), max: self.max.max(o.max) }
    }
    pub fn is_positive(&self) -> bool {
        self.max.x > self.min.x && self.max.y > self.min.y
    }
    /// Grown by `m` on every side (shrunk when negative).
    pub fn expand(&self, m: f32) -> Rect {
        Rect { min: self.min - vec2(m, m), max: self.max + vec2(m, m) }
    }
    pub fn translate(&self, d: Vec2) -> Rect {
        Rect { min: self.min + d, max: self.max + d }
    }
}

/// An RGBA colour, components 0..1, in sRGB as written (the renderer turns it linear for sRGB
/// targets); alpha is linear.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    pub const TRANSPARENT: Color = Color([0.0; 4]);
    pub const WHITE: Color = Color([1.0; 4]);
    pub const BLACK: Color = Color([0.0, 0.0, 0.0, 1.0]);

    pub const fn rgb(r: f32, g: f32, b: f32) -> Color {
        Color([r, g, b, 1.0])
    }
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color([r, g, b, a])
    }
    /// The same colour at alpha `a`.
    pub fn alpha(self, a: f32) -> Color {
        Color([self.0[0], self.0[1], self.0[2], a])
    }
    /// Mixed toward `o` by `t` (0 = self, 1 = o).
    pub fn lerp(self, o: Color, t: f32) -> Color {
        let mut c = [0.0; 4];
        for (i, v) in c.iter_mut().enumerate() {
            *v = self.0[i] + (o.0[i] - self.0[i]) * t;
        }
        Color(c)
    }
}

/// HSV (each 0..1) to RGB.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = (h.rem_euclid(1.0)) * 6.0;
    let f = |n: f32| {
        let k = (n + h6) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

/// RGB (each 0..1) to HSV (each 0..1).
pub fn rgb_to_hsv(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 1e-6 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    [h, s, max]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips() {
        for rgb in [[1.0, 0.0, 0.0], [0.2, 0.6, 0.3], [0.5, 0.5, 0.5], [0.1, 0.2, 0.9]] {
            let back = {
                let [h, s, v] = rgb_to_hsv(rgb);
                hsv_to_rgb(h, s, v)
            };
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 1e-4, "{rgb:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn rect_intersections() {
        let a = Rect::from_min_size(vec2(0.0, 0.0), vec2(10.0, 10.0));
        let b = Rect::from_min_size(vec2(5.0, 5.0), vec2(10.0, 10.0));
        assert_eq!(a.intersect(&b), Rect::from_min_max(vec2(5.0, 5.0), vec2(10.0, 10.0)));
        assert!(!a.intersect(&Rect::from_min_size(vec2(20.0, 0.0), vec2(1.0, 1.0))).is_positive());
    }
}
