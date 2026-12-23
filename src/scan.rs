//! Turns vector strokes into a point stream a galvo scanner can follow.
//!
//! Real scanners have inertia: they need blanked travel points to move between
//! shapes, a few repeated "dwell" points at the start and end of a line so the
//! beam switches on and off in the right place, and lit points spaced closely
//! enough to draw clean lines. This stage adds all of that, within a fixed point
//! budget per frame.

use crate::laser::{Point, Rgb, Stroke};

#[derive(Clone, Debug)]
pub struct ScanConfig {
    /// Points the laser draws per tick (points per second / ticks per second).
    pub max_points: usize,
    /// A frame that does not fit one tick at decent quality may take up to
    /// this many ticks. The picture then refreshes more slowly (it flickers
    /// more on a real laser) instead of losing parts.
    pub max_ticks: usize,
    /// Largest jump between two blanked travel points.
    pub travel_step: f32,
    /// Smallest spacing between lit points; the stage spaces them wider when
    /// the budget is tight.
    pub min_lit_step: f32,
    /// Widest spacing between lit points that still draws clean lines.
    pub max_lit_step: f32,
    /// Blank points held at a stroke's start before switching the beam on.
    pub dwell_on: usize,
    /// Lit points held at a stroke's end before travelling on.
    pub dwell_off: usize,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            max_points: 500,
            max_ticks: 3,
            travel_step: 0.12,
            min_lit_step: 0.015,
            max_lit_step: 0.035,
            dwell_on: 3,
            dwell_off: 2,
        }
    }
}

/// Farthest a point may lie from the middle; the picture reaches to 1.
const FAR: f32 = 4.0;

/// Keeps the beam position between frames so travel from the end of one frame
/// to the start of the next is blanked too.
pub struct Scanner {
    pub config: ScanConfig,
    /// True if the last frame had more detail than the laser can draw, so
    /// its shapes were simplified (very ornate fonts, for example).
    pub simplified: bool,
    last: (f32, f32),
}

impl Scanner {
    pub fn new(config: ScanConfig) -> Self {
        Self { config, simplified: false, last: (0.0, 0.0) }
    }

    pub fn scan(&mut self, strokes: &[Stroke]) -> Vec<Point> {
        let cfg = self.config.clone();
        let mut paths: Vec<(Vec<(f32, f32)>, Rgb)> = strokes
            .iter()
            // A line with a point that is no number is dropped whole. Points
            // far outside are pulled closer: they are dark there anyway, and
            // the way to them must not take forever.
            .filter(|s| !s.points.is_empty() && s.points.iter().all(|p| !p.0.is_nan() && !p.1.is_nan()))
            .map(|s| {
                let mut pts: Vec<_> = s.points.iter().map(|p| (p.0.clamp(-FAR, FAR), p.1.clamp(-FAR, FAR))).collect();
                if s.closed && pts.len() > 1 {
                    pts.push(pts[0]);
                }
                (pts, s.color)
            })
            .collect();

        // Count the points every stroke needs regardless of spacing (travel,
        // dwell, and the vertices that carry its shape), then spread the rest
        // of the budget over the lit length. If the shapes alone need more
        // than the laser can draw, simplify them step by step.
        let limit = cfg.max_points * cfg.max_ticks;
        let mut tolerance = 0.003f32;
        self.simplified = false;
        let (overhead, lit_len) = loop {
            let mut overhead = 0usize;
            let mut lit_len = 0.0f32;
            let mut pos = self.last;
            for (pts, _) in &paths {
                overhead += travel_count(pos, pts[0], cfg.travel_step) + cfg.dwell_on + cfg.dwell_off + 2;
                overhead += shape_vertices(pts).iter().filter(|&&k| k).count();
                lit_len += polyline_len(pts);
                pos = *pts.last().unwrap();
            }
            if overhead * 10 <= limit * 8 || tolerance > 0.1 {
                break (overhead, lit_len);
            }
            // Drop specks (ornate fonts have hundreds: each one costs a blank
            // move), then smooth what is left.
            if paths.len() > 1 {
                let biggest = paths.iter().map(|(p, _)| extent(p)).fold(0.0, f32::max);
                paths.retain(|(p, _)| extent(p) >= (tolerance * 5.0).min(biggest));
            }
            for (pts, _) in &mut paths {
                *pts = simplify(pts, tolerance);
            }
            tolerance *= 1.6;
            self.simplified = true;
        };
        // Spacing that fits the lit length into `ticks` ticks, with a little
        // slack for rounding so the cut below never eats the last stroke.
        let fit = |ticks: usize| {
            let available = (cfg.max_points * ticks).saturating_sub(overhead).max(1);
            lit_len / (available as f32 * 0.97)
        };
        // Use as few ticks as give clean lines; if even the maximum is not
        // enough, space the points wider.
        let ticks = (1..=cfg.max_ticks).find(|&t| fit(t) <= cfg.max_lit_step).unwrap_or(cfg.max_ticks);
        let lit_step = fit(ticks).max(cfg.min_lit_step);

        let mut out = Vec::with_capacity(cfg.max_points * ticks + 16);
        let mut pos = self.last;
        for (pts, color) in &paths {
            // Blanked travel to the stroke's start.
            let start = pts[0];
            let n = travel_count(pos, start, cfg.travel_step);
            for i in 1..=n {
                let t = i as f32 / n as f32;
                out.push(Point::blank(lerp(pos.0, start.0, t), lerp(pos.1, start.1, t)));
            }
            for _ in 0..cfg.dwell_on {
                out.push(Point::blank(start.0, start.1));
            }
            // Lit points along the polyline, evenly spaced by arc length.
            for (x, y) in resample(pts, lit_step) {
                out.push(Point::lit(x, y, *color));
            }
            let end = *pts.last().unwrap();
            for _ in 0..cfg.dwell_off {
                out.push(Point::lit(end.0, end.1, *color));
            }
            pos = end;
        }

        // Hard limit: beyond this the picture would flicker too much.
        out.truncate(limit);
        if let Some(p) = out.last() {
            self.last = (p.x, p.y);
        }
        out
    }
}

/// Turning (in radians) after which a curve needs another exact point.
const TURN_LIMIT: f32 = 0.4; // about 23 degrees

/// Marks the interior vertices that carry the path's shape: every sharp
/// corner, and along curves one vertex each time the direction has turned by
/// `TURN_LIMIT`. Drawing through these keeps small shapes such as letters
/// true even when the points are spaced widely.
fn shape_vertices(pts: &[(f32, f32)]) -> Vec<bool> {
    let mut keep = vec![false; pts.len()];
    let mut turned = 0.0f32;
    for i in 1..pts.len().saturating_sub(1) {
        let (a, b, c) = (pts[i - 1], pts[i], pts[i + 1]);
        let (ux, uy, vx, vy) = (b.0 - a.0, b.1 - a.1, c.0 - b.0, c.1 - b.1);
        if (ux * ux + uy * uy) < 1e-12 || (vx * vx + vy * vy) < 1e-12 {
            continue;
        }
        turned += (ux * vy - uy * vx).atan2(ux * vx + uy * vy).abs();
        if turned >= TURN_LIMIT {
            keep[i] = true;
            turned = 0.0;
        }
    }
    keep
}

/// Points every `step` along the path, plus the start, the end and the
/// vertices that carry its shape, so straight runs cost little and corners
/// and curves stay true.
fn resample(pts: &[(f32, f32)], step: f32) -> Vec<(f32, f32)> {
    let keep = shape_vertices(pts);
    let mut out = vec![pts[0]];
    let mut carry = 0.0; // distance travelled since the last emitted point
    for (i, w) in pts.windows(2).enumerate() {
        let seg = dist(w[0], w[1]);
        let mut d = step - carry;
        while d < seg {
            let t = d / seg;
            out.push((lerp(w[0].0, w[1].0, t), lerp(w[0].1, w[1].1, t)));
            d += step;
        }
        carry = seg - (d - step);
        if keep[i + 1] {
            out.push(w[1]);
            carry = 0.0;
        }
    }
    let end = *pts.last().unwrap();
    if out.last() != Some(&end) {
        out.push(end);
    }
    out
}

/// Ramer-Douglas-Peucker: drops vertices that lie within `tolerance` of the
/// line between their neighbours. Keeps the first and last point.
pub fn simplify(pts: &[(f32, f32)], tolerance: f32) -> Vec<(f32, f32)> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (pts[a], pts[b]);
        let len = dist(pa, pb);
        let mut worst = (0usize, 0.0f32);
        for (i, p) in pts.iter().enumerate().take(b).skip(a + 1) {
            let d = if len < 1e-9 {
                dist(*p, pa)
            } else {
                ((pb.0 - pa.0) * (pa.1 - p.1) - (pa.0 - p.0) * (pb.1 - pa.1)).abs() / len
            };
            if d > worst.1 {
                worst = (i, d);
            }
        }
        if worst.1 > tolerance {
            keep[worst.0] = true;
            stack.push((a, worst.0));
            stack.push((worst.0, b));
        }
    }
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// The larger side of the path's bounding box.
fn extent(pts: &[(f32, f32)]) -> f32 {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pts {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    (x1 - x0).max(y1 - y0)
}

fn travel_count(from: (f32, f32), to: (f32, f32), step: f32) -> usize {
    (dist(from, to) / step).ceil() as usize
}

fn polyline_len(pts: &[(f32, f32)]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Stroke {
        Stroke::closed(vec![(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)], Rgb::new(0.0, 1.0, 0.0))
    }

    #[test]
    fn stays_within_point_budget() {
        let mut s = Scanner::new(ScanConfig { max_points: 100, ..Default::default() });
        let strokes: Vec<Stroke> = (0..60).map(|_| square()).collect();
        assert!(s.scan(&strokes).len() <= 300);
    }

    #[test]
    fn a_heavy_frame_takes_more_ticks_instead_of_losing_strokes() {
        let mut s = Scanner::new(ScanConfig { max_points: 200, ..Default::default() });
        let strokes: Vec<Stroke> = (0..20)
            .map(|i| {
                let x = -0.9 + i as f32 * 0.09;
                Stroke::open(vec![(x, -0.5), (x, 0.5)], Rgb::new(0.0, 1.0, 0.0))
            })
            .collect();
        let out = s.scan(&strokes);
        assert!(out.len() > 200 && out.len() <= 600, "{} points", out.len());
        let last = strokes.last().unwrap().points[1];
        assert!(out.iter().any(|p| p.is_lit() && dist((p.x, p.y), last) < 1e-4), "last stroke must be complete");
    }

    #[test]
    fn travel_between_strokes_is_blanked() {
        let mut s = Scanner::new(ScanConfig::default());
        let a = Stroke::open(vec![(-0.9, 0.0), (-0.5, 0.0)], Rgb::new(1.0, 0.0, 0.0));
        let b = Stroke::open(vec![(0.5, 0.0), (0.9, 0.0)], Rgb::new(1.0, 0.0, 0.0));
        let pts = s.scan(&[a, b]);
        // No lit point may lie in the gap between the two strokes.
        assert!(pts.iter().filter(|p| p.is_lit()).all(|p| p.x <= -0.5 + 1e-4 || p.x >= 0.5 - 1e-4));
    }

    #[test]
    fn a_long_smooth_curve_fits_without_being_cut() {
        // 240 short segments, like the Lissajous figure.
        let pts: Vec<(f32, f32)> = (0..240)
            .map(|i| {
                let t = i as f32 / 240.0 * std::f32::consts::TAU;
                (0.6 * (2.0 * t).sin(), 0.6 * (3.0 * t).sin())
            })
            .collect();
        let mut s = Scanner::new(ScanConfig::default());
        let out = s.scan(&[Stroke::closed(pts.clone(), Rgb::new(0.0, 1.0, 1.0))]);
        assert!(out.len() < 500, "used {} points", out.len());
        let last_lit = out.iter().rev().find(|p| p.is_lit()).unwrap();
        assert!(dist((last_lit.x, last_lit.y), pts[0]) < 1e-4, "closed shape must end where it started");
    }

    #[test]
    fn small_curves_keep_their_shape_at_wide_spacing() {
        // A circle the size of a letter's bowl, with spacing wider than it.
        let r = 0.03;
        let circle: Vec<(f32, f32)> = (0..48)
            .map(|i| {
                let a = i as f32 / 48.0 * std::f32::consts::TAU;
                (r * a.cos(), r * a.sin())
            })
            .collect();
        let out = resample(&circle, 0.2);
        assert!(out.len() >= 12, "only {} points left", out.len());
        for p in &out {
            assert!((dist(*p, (0.0, 0.0)) - r).abs() < 1e-4);
        }
    }

    #[test]
    fn too_much_detail_is_simplified_not_cut() {
        // A long zigzag with 2000 tiny teeth: far more corners than points.
        let zigzag: Vec<(f32, f32)> =
            (0..2000).map(|i| (-0.9 + 1.8 * i as f32 / 1999.0, if i % 2 == 0 { 0.0 } else { 0.004 })).collect();
        let mut s = Scanner::new(ScanConfig::default());
        let out = s.scan(&[Stroke::open(zigzag, Rgb::new(1.0, 0.0, 0.0))]);
        assert!(s.simplified);
        assert!(out.len() < 1500);
        let last_lit = out.iter().rev().find(|p| p.is_lit()).unwrap();
        assert!((last_lit.x - 0.9).abs() < 1e-4, "the stroke must reach its end");
    }

    #[test]
    fn specks_are_dropped_before_big_shapes_suffer() {
        // One square and 400 tiny specks, like a chalk-textured font.
        let mut strokes = vec![square()];
        for i in 0..400 {
            let (x, y) = (-0.8 + (i % 20) as f32 * 0.08, -0.8 + (i / 20) as f32 * 0.08);
            strokes.push(Stroke::closed(vec![(x, y), (x + 0.004, y), (x, y + 0.004)], Rgb::new(0.0, 1.0, 0.0)));
        }
        let mut s = Scanner::new(ScanConfig::default());
        let out = s.scan(&strokes);
        assert!(s.simplified);
        for c in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            assert!(out.iter().any(|p| p.is_lit() && dist((p.x, p.y), c) < 1e-5), "square corner {c:?} lost");
        }
    }

    #[test]
    fn corners_are_hit_exactly() {
        let mut s = Scanner::new(ScanConfig::default());
        let out = s.scan(&[square()]);
        for c in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            assert!(out.iter().any(|p| p.is_lit() && dist((p.x, p.y), c) < 1e-5), "corner {c:?} missing");
        }
    }

    #[test]
    fn lit_lines_are_drawn_densely() {
        let mut s = Scanner::new(ScanConfig::default());
        let pts = s.scan(&[square()]);
        let lit: Vec<_> = pts.iter().filter(|p| p.is_lit()).collect();
        for w in lit.windows(2) {
            assert!(dist((w[0].x, w[0].y), (w[1].x, w[1].y)) < 0.05);
        }
    }
}

#[cfg(test)]
mod effect_budget {
    use super::*;
    use crate::analysis::AudioFeatures;
    use crate::effects::{EffectCtx, Params, all_effects};
    use crate::font::TextLayouts;
    use crate::svg::Artwork;

    /// With the default look every effect fits one tick (full refresh rate),
    /// and no setting may hit the hard limit, where strokes would be cut.
    #[test]
    fn effects_fit_their_budget() {
        let audio = AudioFeatures::busy();
        let text = TextLayouts::default();
        let art = Artwork::default();
        for knob in [0.0, 0.4, 1.0] {
            let params = Params([knob; 8]);
            for mut e in all_effects() {
                // Run for a while first: some effects build up a history.
                let mut strokes = Vec::new();
                for step in 0..=120 {
                    let ctx = EffectCtx {
                        time: step as f32 / 60.0,
                        audio: &audio,
                        params: &params,
                        beat_pulse: 1.0,
                        bar_pulse: 1.0,
                        hue_shift: 0.0,
                        text: &text,
                        art: &art,
                        look: Default::default(),
                    };
                    strokes = e.render(&ctx);
                }
                let mut s = Scanner::new(ScanConfig::default());
                let out = s.scan(&strokes);
                let limit = s.config.max_points * s.config.max_ticks;
                assert!(out.len() < limit, "{} hits the hard limit at knob {knob}", e.name());
                if knob == 0.4 {
                    assert!(out.len() <= s.config.max_points, "{} needs {} points at knob {knob}", e.name(), out.len());
                }
            }
        }
    }
}
