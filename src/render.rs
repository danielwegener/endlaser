//! A software "dry run" renderer: draws point frames as glowing beams into an
//! image, with no laser attached. Used for preview stills and animations.

use crate::font::TextShape;
use crate::laser::Point;

/// How much of a tile the projection area fills.
pub const FILL: f32 = 0.95;

/// A floating-point RGB canvas. Light adds up; `to_rgb8` tone-maps it.
pub struct Raster {
    pub width: usize,
    pub height: usize,
    buf: Vec<[f32; 3]>,
}

impl Raster {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, buf: vec![[0.0; 3]; width * height] }
    }

    pub fn clear(&mut self) {
        self.buf.fill([0.0; 3]);
    }

    /// Draws one frame into the tile at (x0, y0), `w` by `h` pixels. The
    /// projection area is a square as wide as the tile, centred in it; a
    /// flatter tile crops top and bottom. `weight` scales the light, e.g. 1/n
    /// when n frames share one image (like a camera's exposure).
    pub fn draw_frame(&mut self, frame: &[Point], x0: usize, y0: usize, w: usize, h: usize, weight: f32) {
        let half = w as f32 * 0.5;
        let (cx, cy) = (x0 as f32 + half, y0 as f32 + h as f32 * 0.5);
        let to_px = |p: &Point| (cx + p.x * half * FILL, cy - p.y * half * FILL);
        let clip = (x0 as i32, y0 as i32, (x0 + w) as i32, (y0 + h) as i32);
        for pair in frame.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if !(a.is_lit() && b.is_lit()) {
                continue;
            }
            let (ax, ay) = to_px(&a);
            let (bx, by) = to_px(&b);
            let steps = ((bx - ax).hypot(by - ay) / 0.7).ceil().max(1.0) as usize;
            let c = [b.color.r * weight, b.color.g * weight, b.color.b * weight];
            for s in 0..steps {
                let t = s as f32 / steps as f32;
                self.splat(ax + (bx - ax) * t, ay + (by - ay) * t, c, clip);
            }
        }
    }

    /// The beams in fog: a faint ray from the laser at `from` (in pixels) to
    /// every few lit points of its picture. `cx` and `cy` are the middle of
    /// the picture, `half` half its side.
    pub fn draw_fog(&mut self, frame: &[Point], from: (f32, f32), (cx, cy): (f32, f32), half: f32, weight: f32) {
        for p in frame.iter().step_by(4).filter(|p| p.is_lit()) {
            let (dx, dy) = (cx + p.x * half * FILL - from.0, cy - p.y * half * FILL - from.1);
            let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as usize;
            for s in 0..steps {
                let t = s as f32 / steps as f32;
                let (x, y) = ((from.0 + dx * t) as i32, (from.1 + dy * t) as i32);
                if x >= 0 && y >= 0 && x < self.width as i32 && y < self.height as i32 {
                    let px = &mut self.buf[y as usize * self.width + x as usize];
                    for (c, add) in px.iter_mut().zip([p.color.r, p.color.g, p.color.b]) {
                        *c += add * weight;
                    }
                }
            }
        }
    }

    /// A caption: the text's outlines as thin lines. (x, y) is the left end
    /// of the baseline, `em_px` the font size in pixels.
    pub fn label(&mut self, shape: &TextShape, x: f32, y: f32, em_px: f32, color: [f32; 3]) {
        for contour in &shape.contours {
            for w in contour.windows(2) {
                let (a, b) = (w[0], w[1]);
                let (ax, ay, bx, by) = (x + a.0 * em_px, y - a.1 * em_px, x + b.0 * em_px, y - b.1 * em_px);
                let steps = ((bx - ax).hypot(by - ay) / 0.5).ceil().max(1.0) as usize;
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let (px, py) = ((ax + (bx - ax) * t).round() as i32, (ay + (by - ay) * t).round() as i32);
                    if px >= 0 && py >= 0 && px < self.width as i32 && py < self.height as i32 {
                        let p = &mut self.buf[py as usize * self.width + px as usize];
                        for i in 0..3 {
                            p[i] = p[i].max(color[i]);
                        }
                    }
                }
            }
        }
    }

    /// A filled dot, for simple indicators such as beat lamps.
    pub fn dot(&mut self, x: f32, y: f32, r: f32, color: [f32; 3]) {
        let ri = r.ceil() as i32 + 1;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                let (px, py) = (x as i32 + dx, y as i32 + dy);
                if px < 0 || py < 0 || px >= self.width as i32 || py >= self.height as i32 {
                    continue;
                }
                let d = ((dx * dx + dy * dy) as f32).sqrt();
                let k = (r - d + 0.5).clamp(0.0, 1.0);
                let p = &mut self.buf[py as usize * self.width + px as usize];
                for i in 0..3 {
                    p[i] = p[i] * (1.0 - k) + color[i] * k;
                }
            }
        }
    }

    /// Additive glow around one beam position: a sharp core plus a soft halo.
    fn splat(&mut self, x: f32, y: f32, c: [f32; 3], clip: (i32, i32, i32, i32)) {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let (px, py) = (x as i32 + dx, y as i32 + dy);
                if px < clip.0 || py < clip.1 || px >= clip.2 || py >= clip.3 {
                    continue;
                }
                if px >= self.width as i32 || py >= self.height as i32 {
                    continue;
                }
                let d2 = (dx * dx + dy * dy) as f32;
                let k = 0.9 * (-d2 / 0.8).exp() + 0.06 * (-d2 / 8.0).exp();
                let p = &mut self.buf[py as usize * self.width + px as usize];
                p[0] += c[0] * k;
                p[1] += c[1] * k;
                p[2] += c[2] * k;
            }
        }
    }

    /// 8-bit RGB with soft tone mapping, so overlapping beams bloom instead
    /// of clipping hard.
    pub fn to_rgb8(&self) -> Vec<u8> {
        self.buf.iter().flat_map(|p| p.map(|c| ((1.0 - (-c).exp()) * 255.0) as u8)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::laser::Rgb;

    #[test]
    fn draws_only_lit_segments() {
        let mut r = Raster::new(100, 100);
        let red = Rgb::new(1.0, 0.0, 0.0);
        // A lit line on the left, a blank move to the right.
        let frame = [Point::lit(-0.8, 0.0, red), Point::lit(-0.4, 0.0, red), Point::blank(0.8, 0.0)];
        r.draw_frame(&frame, 0, 0, 100, 100, 1.0);
        let px = r.to_rgb8();
        let at = |x: usize, y: usize| px[(y * 100 + x) * 3];
        assert!(at(20, 50) > 100, "lit line must show");
        assert_eq!(at(80, 50), 0, "blank move must stay dark");
    }
}
