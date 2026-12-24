//! Effects in the style of green code on old screens: falling glyphs, bit
//! streams, a wireframe floor, slow-motion ripples and a typing terminal.
//! They are green in every look.

use std::f32::consts::TAU;

use crate::effects::{Effect, EffectCtx};
use crate::font::TextLayouts;
use crate::laser::Stroke;
use crate::svg::Artwork;

/// Number of different glyphs the code effects draw.
pub const GLYPHS: u32 = 40;

pub(crate) fn hash(a: u32, b: u32, c: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// 0..1 from a hash.
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// An invented glyph: one line through a few nodes of a 3 by 4 grid, in a
/// box 0.6 wide and 1 high around the origin. One stroke per glyph keeps a
/// screen full of them cheap for the laser. The same id gives the same glyph.
pub fn glyph(id: u32) -> Vec<(f32, f32)> {
    let mut h = hash(id, 0x51, 7);
    let mut next = |n: u32| {
        h = hash(h, 3, 11);
        ((h >> 8) % n) as i32
    };
    let mut nodes = vec![(next(3), next(4))];
    let mut dir = (0, 0);
    let steps = 3 + next(3);
    for _ in 0..steps {
        let (c, r) = *nodes.last().unwrap();
        for _ in 0..12 {
            let to = (next(3), next(4));
            let (dc, dr) = (to.0 - c, to.1 - r);
            // Along the grid or on its diagonals, never back over a node and
            // never straight on (that corner would not show).
            let straight = dc == 0 || dr == 0 || dc.abs() == dr.abs();
            let step = (dc.signum(), dr.signum());
            if straight && step != dir && step != (-dir.0, -dir.1) && !nodes.contains(&to) {
                nodes.push(to);
                dir = step;
                break;
            }
        }
    }
    nodes.iter().map(|&(c, r)| ((c - 1) as f32 * 0.3, (r as f32 - 1.5) / 3.0)).collect()
}

/// Time step since the effect's last picture, safe against clock jumps.
pub(crate) fn tick(last_time: &mut f32, time: f32) -> f32 {
    let dt = (time - *last_time).clamp(0.0, 0.1);
    *last_time = time;
    dt
}

/// Rotation by `angle`, shrunk so that a picture filling the square
/// -1..1 still fits it afterwards.
fn turn(angle: f32) -> impl Fn((f32, f32)) -> (f32, f32) {
    let (cs, sn) = (angle.cos(), angle.sin());
    let k = 1.0 / (cs.abs() + sn.abs());
    move |(x, y)| (k * (x * cs - y * sn), k * (x * sn + y * cs))
}

/// Columns of glyphs with a bright head running down and a fading tail.
/// The glyphs stand still; the light moves over them.
#[derive(Default)]
pub struct CodeRain {
    /// Rows fallen so far.
    fall: f32,
    last_time: f32,
}

impl Effect for CodeRain {
    fn name(&self) -> &'static str {
        "Code-Regen"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        const ROWS: usize = 6;
        const TAIL: [f32; 4] = [1.0, 0.75, 0.5, 0.28];
        let dt = tick(&mut self.last_time, ctx.time);
        self.fall += dt * ctx.params.speed() * 7.0 * (1.0 + 1.5 * ctx.kick());

        let cols = 3 + (ctx.params.complexity() * 4.99) as usize;
        let s = ctx.params.size();
        let lean = ctx.params.rotation() * 0.2;
        let half_w = s * (1.0 - lean.abs());
        let (col_w, row_h) = (2.0 * half_w / cols as f32, 2.0 * s / ROWS as f32);
        let height = (row_h * 0.8).min(col_w * 1.3) * (1.0 + 0.12 * ctx.kick());

        let mut strokes = Vec::new();
        for c in 0..cols {
            let col = c as u32;
            let cycle = (ROWS + TAIL.len()) as u32 + hash(col, 2, 0) % 3;
            let pos = self.fall * (0.6 + 0.8 * unit(hash(col, 1, 0))) + (hash(col, 3, 0) % cycle) as f32;
            let (lap, head) = ((pos / cycle as f32) as u32, pos as u32 % cycle);
            let x = -half_w + col_w * (c as f32 + 0.5);
            let mut column = Vec::new();
            for (k, level) in TAIL.iter().enumerate() {
                let Some(row) = head.checked_sub(k as u32).filter(|&r| r < ROWS as u32) else { continue };
                // The head flickers through glyphs; the tail keeps them.
                let flicker = if k == 0 { (ctx.time * 9.0) as u32 } else { lap };
                let y = s - row_h * (row as f32 + 0.5);
                let pts = glyph(hash(col, row, flicker) % GLYPHS)
                    .into_iter()
                    .map(|(gx, gy)| {
                        let py = y + gy * height;
                        (x + gx * height + lean * py, py)
                    })
                    .collect();
                let glow = if k == 0 { 0.75 + 0.25 * ctx.kick() } else { 0.0 };
                column.push(Stroke::open(pts, ctx.code_color(glow).scaled(*level)));
            }
            // Every other column bottom-up, so the beam does not fly back.
            if c % 2 == 1 {
                column.reverse();
            }
            strokes.append(&mut column);
        }
        strokes
    }
}

/// Rows of zeros and ones running sideways, each row against the next. Some
/// bits flip on every beat; bass, mids and highs light a row each.
#[derive(Default)]
pub struct BitStream {
    /// Cells scrolled so far.
    scroll: f32,
    last_time: f32,
}

impl Effect for BitStream {
    fn name(&self) -> &'static str {
        "Binär-Strom"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        const CELLS: usize = 6;
        let dt = tick(&mut self.last_time, ctx.time);
        self.scroll += dt * ctx.params.speed() * 1.2 * (1.0 + 2.0 * ctx.kick());

        let rows = 2 + (ctx.params.complexity() * 2.99) as usize;
        let s = ctx.params.size();
        let cell_w = 2.0 * s / CELLS as f32;
        let row_h = (2.0 * s / rows as f32).min(cell_w * 1.5);
        let (w, h) = (cell_w * 0.26, row_h * 0.36);
        let turned = turn(ctx.params.rotation() * 0.12);
        let bands = [ctx.audio.bass, ctx.audio.mid, ctx.audio.high];
        let beat = ctx.audio.beat_count as u32;

        let mut strokes = Vec::new();
        for r in 0..rows {
            let y = row_h * ((rows - 1) as f32 / 2.0 - r as f32);
            let dir = if r % 2 == 0 { 1.0 } else { -1.0 };
            let offset = self.scroll * (1.0 + 0.3 * r as f32) * dir;
            let first = offset.floor();
            let level = 0.45 + 0.55 * bands[r % 3].min(1.0);
            let mut row = Vec::new();
            for i in 0..=CELLS {
                let cell = first as i32 + i as i32;
                let x = -s + (cell as f32 - offset + 0.5) * cell_w;
                // Bits fade in and out at the edges.
                let fade = ((s - w - x.abs()) / (cell_w * 0.6)).clamp(0.0, 1.0);
                if fade < 0.05 {
                    continue;
                }
                let flips = hash(r as u32, cell as u32, 7).is_multiple_of(3);
                let one = hash(r as u32, cell as u32, if flips { beat } else { 0 }) & 1 == 1;
                let at = |px: f32, py: f32| turned((x + px, y + py));
                row.push(if one {
                    let pts = vec![at(-w * 0.8, h * 0.5), at(0.0, h), at(0.0, -h)];
                    Stroke::open(pts, ctx.code_color(0.6).scaled(level * fade))
                } else {
                    let pts = vec![at(0.0, h), at(w, h * 0.5), at(w, -h * 0.5), at(0.0, -h), at(-w, -h * 0.5), at(-w, h * 0.5)];
                    Stroke::closed(pts, ctx.code_color(0.0).scaled(level * fade))
                });
            }
            if r % 2 == 1 {
                row.reverse();
            }
            strokes.append(&mut row);
        }
        strokes
    }
}

/// A flight over a wireframe floor that runs to the horizon. Above half
/// complexity there is a ceiling too, and the floor becomes a corridor.
#[derive(Default)]
pub struct GridFlight {
    /// Grid cells flown so far.
    travel: f32,
    last_time: f32,
}

impl Effect for GridFlight {
    fn name(&self) -> &'static str {
        "Gitterflug"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        const CROSS_LINES: usize = 4;
        const SPACING: f32 = 0.7;
        const FAR: f32 = CROSS_LINES as f32 + 1.0;
        let dt = tick(&mut self.last_time, ctx.time);
        self.travel += dt * ctx.params.speed() * 1.5 * (1.0 + 2.0 * ctx.kick());

        let c = ctx.params.complexity();
        let corridor = c >= 0.5;
        let side = if c < 0.25 || (0.5..0.75).contains(&c) { 1 } else { 2 };
        // The vanishing point: above the middle for a floor alone.
        let vanish = if corridor { 0.0 } else { 0.3 };
        // A floor alone sits in the lower half; lift it into the middle.
        let lift = if corridor { 0.0 } else { 0.45 };
        let s = ctx.params.size();
        let roll = turn(ctx.params.rotation() * 0.18 * (ctx.time * ctx.params.speed() * 0.4).sin());
        let phase = self.travel.fract();

        let mut strokes = Vec::new();
        let mut plane = |flip: f32| {
            // A floor point `x` to the side and `z` ahead (1 = at our feet).
            let project = |x: f32, z: f32| roll((s * x / z, s * (lift + flip * (vanish - (vanish + 1.0) / z))));
            // Lines running away from us; those starting outside the picture
            // begin at its edge.
            for (n, j) in (-side..=side).enumerate() {
                let x = j as f32 * SPACING;
                let mut pts = vec![project(x, x.abs().max(1.0)), project(x, FAR)];
                if n % 2 == 1 {
                    pts.reverse();
                }
                strokes.push(Stroke::open(pts, ctx.code_color(0.0).scaled(0.75)));
            }
            // Lines across, coming towards us.
            for i in 0..CROSS_LINES {
                let z = 1.0 + (i + 1) as f32 - phase;
                let half = (side as f32 * SPACING).min(z);
                let mut pts = vec![project(-half, z), project(half, z)];
                if i % 2 == 1 {
                    pts.reverse();
                }
                // They appear at the horizon and vanish at our feet.
                let fade = ((FAR - z) * 2.0).clamp(0.0, 1.0) * ((z - 1.0) * 4.0).clamp(0.0, 1.0);
                let glow = 0.5 * ctx.kick() * (1.0 - (z - 1.0) / (FAR - 1.0));
                strokes.push(Stroke::open(pts, ctx.code_color(glow).scaled(fade * (1.0 - 0.12 * (z - 1.0)))));
            }
        };
        plane(1.0);
        if corridor {
            plane(-1.0);
        }
        strokes
    }
}

/// A shot in slow motion: a streak crosses the picture and leaves rings in
/// the air that widen and fade. One shot every one, two or four beats,
/// depending on the speed.
pub struct BulletTime;

impl Effect for BulletTime {
    fn name(&self) -> &'static str {
        "Zeitlupe"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        const RING_POINTS: usize = 20;
        let speed = ctx.params.speed();
        let beats = if speed < 0.6 {
            4
        } else if speed < 1.4 {
            2
        } else {
            1
        };
        // Where the streak is on its way across, 0..1.
        let shot = ((ctx.audio.beat_count % beats) as f32 + ctx.audio.beat_phase.clamp(0.0, 1.0)) / beats as f32;
        let rings = 4 + (ctx.params.complexity() * 4.99) as usize;
        let s = ctx.params.size();
        let tilt = turn(ctx.params.rotation() * 0.3);
        // The path runs from far left to near right.
        let path = |u: f32| (s * (-0.8 + 1.6 * u), s * (0.15 - 0.3 * u));

        let mut strokes = Vec::new();
        for k in 0..rings {
            let u = (k as f32 + 0.5) / rings as f32;
            // Time since the streak passed this point, in shots.
            let age = (shot - u).rem_euclid(1.0);
            let near = 0.55 + 0.65 * u;
            let r = s * near * (0.05 + 0.42 * (1.0 - (1.0 - age).powi(3))) * (1.0 + 0.1 * ctx.kick());
            let (cx, cy) = path(u);
            let pts = (0..RING_POINTS)
                .map(|i| {
                    let a = i as f32 / RING_POINTS as f32 * TAU;
                    // A slight ripple that calms as the ring widens.
                    let ripple = 1.0 + 0.08 * (1.0 - age) * (3.0 * a + age * 14.0).sin();
                    tilt((cx + 0.4 * r * ripple * a.cos(), cy + r * ripple * a.sin()))
                })
                .collect();
            let fade = (1.0 - age).powf(1.5);
            if fade > 0.03 {
                strokes.push(Stroke::closed(pts, ctx.code_color(0.5 * (1.0 - age).powi(4)).scaled(fade)));
            }
        }
        let (tail, tip) = (path((shot - 0.14).max(0.0)), path(shot));
        strokes.push(Stroke::open(vec![tilt(tail), tilt(tip)], ctx.code_color(1.0)));
        strokes
    }
}

/// The show's text typed onto a terminal, letter by letter, with a block
/// cursor. When the text is complete the cursor blinks for a moment, then
/// the typing starts again.
pub struct Terminal;

impl Effect for Terminal {
    fn name(&self) -> &'static str {
        "Terminal"
    }
    fn is_ready(&self, text: &TextLayouts, _art: &Artwork) -> bool {
        !text.lines.is_empty()
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        const HOLD_KEYS: usize = 16;
        let lines = &ctx.text.lines;
        if lines.is_empty() {
            return Vec::new();
        }
        let cap = lines[0].cap_height;
        let spacing = cap * 1.6;
        let (cursor_w, gap) = (cap * 0.5, cap * 0.18);
        let block_w = lines.iter().map(|l| l.width).fold(0.0, f32::max) + gap + cursor_w;
        let block_h = cap + spacing * (lines.len() - 1) as f32;
        let size = ctx.params.size();
        let s = (2.0 * size * 0.92 / block_w).min(2.0 * size * 0.6 / block_h);

        // One key press moves the cursor by `key`; a line takes as many as
        // its width needs.
        let key = cap * 0.75;
        let keys: Vec<usize> = lines.iter().map(|l| (l.width / key).ceil() as usize).collect();
        let total: usize = keys.iter().sum();
        let mut typed = (ctx.time * ctx.params.speed() * 11.0) as usize % (total + HOLD_KEYS);
        let done = typed >= total;

        let mut strokes = Vec::new();
        let mut cursor = None;
        for (row, line) in lines.iter().enumerate() {
            let at = |x: f32, y: f32| (s * (x - block_w / 2.0), s * (block_h / 2.0 - cap - spacing * row as f32 + y));
            let last_row = row + 1 == lines.len();
            // How far this line is written.
            let written = if typed >= keys[row] { line.width } else { typed as f32 * key };
            // The cursor follows the last letter, or the spaces typed after it.
            let mut end = (written - key).max(0.0);
            for contour in &line.contours {
                let right = contour.iter().map(|p| p.0).fold(f32::MIN, f32::max);
                if right <= written + 1e-4 {
                    end = end.max(right);
                    strokes.push(Stroke::open(contour.iter().map(|&(x, y)| at(x, y)).collect(), ctx.code_color(0.0)));
                }
            }
            if typed < keys[row] || last_row {
                let x = end + gap;
                cursor = Some(vec![at(x, 0.0), at(x + cursor_w, 0.0), at(x + cursor_w, cap), at(x, cap)]);
                break;
            }
            typed -= keys[row];
        }
        // The cursor is solid while typing and blinks once the text stands.
        if let Some(pts) = cursor.filter(|_| !done || (ctx.time * 2.5).fract() < 0.5) {
            strokes.push(Stroke::closed(pts, ctx.code_color(1.0).scaled(0.7 + 0.3 * ctx.kick())));
        }
        // With small letters the first cursor is hardly more than a spot. All
        // the light in one place is no picture, so wait for more letters.
        const SMALLEST: f32 = 0.12;
        let points = || strokes.iter().flat_map(|s| &s.points);
        let span = |of: fn(&(f32, f32)) -> f32| {
            let (low, high) = points().map(of).fold((f32::MAX, f32::MIN), |(low, high), v| (low.min(v), high.max(v)));
            high - low
        };
        if span(|p| p.0).max(span(|p| p.1)) < SMALLEST {
            return Vec::new();
        }
        strokes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_are_single_lines_inside_their_box() {
        let mut shapes = std::collections::HashSet::new();
        for id in 0..GLYPHS {
            let g = glyph(id);
            assert!(g.len() >= 3, "glyph {id} has only {} nodes", g.len());
            assert!(g.iter().all(|&(x, y)| x.abs() <= 0.3 + 1e-6 && y.abs() <= 0.5 + 1e-6));
            assert_eq!(g, glyph(id), "glyph {id} must not change");
            shapes.insert(format!("{g:?}"));
        }
        assert!(shapes.len() as u32 >= GLYPHS * 3 / 4, "too many glyphs look the same");
    }

    /// Small letters in any font: the safety stage never has to go dark
    /// because all the light is in one spot, and the text does appear.
    #[test]
    fn the_terminal_never_starts_with_a_mere_spot() {
        use crate::analysis::AudioFeatures;
        use crate::effects::{Look, Params};
        use crate::font::{VectorFont, system_fonts};
        use crate::safety::{SafetyConfig, SafetyStage, SafetyStatus};
        use crate::scan::{ScanConfig, Scanner};
        let fonts = system_fonts();
        let (audio, art) = (AudioFeatures::busy(), Artwork::default());
        let mut names = vec![VectorFont::default_font(&fonts)];
        names.extend(["Arial Bold", "Times New Roman", "Verdana"].map(|name| VectorFont::find(&fonts, name)));
        for font in names.into_iter().flatten() {
            for words in ["LASER SHOW\nJETZT", "EIN ZIEMLICH LANGER TEXT IN EINER ZEILE"] {
                let text = TextLayouts::new(words, Some(font.clone()));
                for knob in [0.3, 0.5, 1.0] {
                    let params = Params([knob; 8]);
                    let (mut scanner, mut safety, mut lit) = (Scanner::new(ScanConfig::default()), SafetyStage::new(SafetyConfig::default()), 0);
                    for step in 0..120 {
                        let ctx = EffectCtx {
                            text: &text,
                            art: &art,
                            look: Look::Colorful,
                            time: step as f32 / 60.0,
                            audio: &audio,
                            params: &params,
                            beat_pulse: 0.0,
                            bar_pulse: 0.0,
                            hue_shift: 0.0,
                        };
                        let frame = safety.apply(scanner.scan(&Terminal.render(&ctx)));
                        assert_eq!(frame.report().status, SafetyStatus::Ok, "{words} at knob {knob}, step {step}");
                        lit += frame.report().lit_points;
                    }
                    assert!(lit > 0, "{words} at knob {knob} never appears");
                }
            }
        }
    }
}
