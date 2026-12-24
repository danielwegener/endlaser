//! A flight through a winding valley between wireframe mountains, in 3D.

use std::f32::consts::TAU;

use crate::effects::{Effect, EffectCtx};
use crate::laser::{Rgb, Stroke};
use crate::matrix::{hash, tick};

/// Where a row of the landscape disappears under us. They are one apart.
const NEAR: f32 = 1.0;
/// Distance between the lines that run away from us.
const SPACING: f32 = 0.75;
/// The camera above the bottom of the valley.
const EYE: f32 = 0.95;
/// After so many rows the landscape repeats. A whole number of bends fits.
const LOOP: f32 = 4096.0;
const BEND: f32 = TAU * 280.0 / LOOP;

type P = (f32, f32);

/// The valley's middle at row `z`, as a sideways shift, and how fast that
/// changes there.
fn valley(z: f32) -> (f32, f32) {
    let (a, b) = (BEND * z, BEND * 0.4 * z);
    (1.4 * a.sin() + 1.8 * b.sin(), BEND * (1.4 * a.cos() + 0.72 * b.cos()))
}

/// The height of a grid node: flat in the valley, rising to both sides.
fn height(column: i32, row: u32) -> f32 {
    let rise = [0.0, 0.25, 1.5, 2.3][column.unsigned_abs().min(3) as usize];
    let rough = (hash(column as u32, row, 0x3d9) & 0xffff) as f32 / 65_535.0;
    rise * (0.3 + 0.7 * rough)
}

/// The part of a line inside the square from -1 to 1. Nothing outside is
/// drawn, so nothing is wasted on it.
fn clip(a: P, b: P) -> Option<(P, P)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut from, mut to) = (0.0f32, 1.0f32);
    for (d, room) in [(-dx, a.0 + 1.0), (dx, 1.0 - a.0), (-dy, a.1 + 1.0), (dy, 1.0 - a.1)] {
        if d.abs() < 1e-9 {
            if room < 0.0 {
                return None;
            }
        } else if d < 0.0 {
            from = from.max(room / d);
        } else {
            to = to.min(room / d);
        }
    }
    let at = |t: f32| (a.0 + dx * t, a.1 + dy * t);
    // An end inside the picture stays exactly as it is, so that `draw` sees
    // where two pieces meet. Calculating it again would round it.
    (from < to).then(|| (if from > 0.0 { at(from) } else { a }, if to < 1.0 { at(to) } else { b }))
}

/// Adds a line to the picture, cut off at the picture's edge.
pub(crate) fn draw(strokes: &mut Vec<Stroke>, line: &[P], color: Rgb) {
    let mut run: Vec<P> = Vec::new();
    for pair in line.windows(2) {
        let Some((a, b)) = clip(pair[0], pair[1]) else { continue };
        if run.last() != Some(&a) {
            if run.len() > 1 {
                strokes.push(Stroke::open(std::mem::take(&mut run), color));
            }
            run = vec![a];
        }
        run.push(b);
    }
    if run.len() > 1 {
        strokes.push(Stroke::open(run, color));
    }
}

/// What the landscape drawn so far hides: the height of its outline for each
/// column of the picture, from the front to the back.
struct Outline([f32; Outline::COLUMNS]);

impl Outline {
    const COLUMNS: usize = 401;
    /// Nothing further to the side than this is drawn.
    const EDGE: f32 = 1.6;

    fn new() -> Self {
        Self([f32::NEG_INFINITY; Self::COLUMNS])
    }

    fn column(x: f32) -> f32 {
        (x / Self::EDGE + 1.0) / 2.0 * (Self::COLUMNS - 1) as f32
    }

    fn sees(&self, (x, y): P) -> bool {
        x.abs() <= Self::EDGE && y >= self.0[Self::column(x).round() as usize] - 0.004
    }

    /// Everything below this ridge is hidden from now on.
    fn add(&mut self, ridge: &[P]) {
        for pair in ridge.windows(2) {
            let ((xa, ya), (xb, yb)) = (pair[0], pair[1]);
            let (from, to) = (Self::column(xa).clamp(0.0, 400.0), Self::column(xb).clamp(0.0, 400.0));
            for i in from.ceil() as usize..=to.floor() as usize {
                let x = (i as f32 / (Self::COLUMNS - 1) as f32 * 2.0 - 1.0) * Self::EDGE;
                let y = ya + (yb - ya) * ((x - xa) / (xb - xa).max(1e-6)).clamp(0.0, 1.0);
                self.0[i] = self.0[i].max(y);
            }
        }
    }

    /// The parts of a line that can be seen.
    fn visible(&self, line: &[P]) -> Vec<Vec<P>> {
        const STEP: f32 = 0.01;
        let mut runs: Vec<Vec<P>> = Vec::new();
        let mut open = false;
        for pair in line.windows(2) {
            let ((xa, ya), (xb, yb)) = (pair[0], pair[1]);
            let steps = (((xb - xa).abs().max((yb - ya).abs()) / STEP).ceil().min(1000.0) as usize).max(1);
            let at = |i: usize| (xa + (xb - xa) * i as f32 / steps as f32, ya + (yb - ya) * i as f32 / steps as f32);
            for i in 0..=steps {
                let sees = self.sees(at(i));
                match (open, sees) {
                    (false, true) => runs.push(vec![at(i)]),
                    // It ended at the step before this one.
                    (true, false) if i > 0 => runs.last_mut().expect("a run is open").push(at(i - 1)),
                    (true, true) if i == steps => runs.last_mut().expect("a run is open").push(at(i)),
                    _ => {}
                }
                open = sees;
            }
        }
        // Crumbs cost the laser a jump each and show nothing.
        runs.retain(|run| run.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).sum::<f32>() > 0.05);
        runs
    }
}

/// Low over the valley floor, banking into the bends. The mountains rise with
/// the bass and jump on the beat. From half complexity a sun stands on the
/// horizon, from three quarters the mountains get another ridge.
#[derive(Default)]
pub struct ValleyFlight {
    /// Rows flown so far.
    travel: f32,
    last_time: f32,
}

impl Effect for ValleyFlight {
    fn name(&self) -> &'static str {
        "3D-Gitterflug"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let dt = tick(&mut self.last_time, ctx.time);
        self.travel = (self.travel + dt * ctx.params.speed() * 1.6 * (1.0 + 1.2 * ctx.kick())).rem_euclid(LOOP);
        let (row, phase) = (self.travel.floor(), self.travel.fract());

        let c = ctx.params.complexity();
        // Rows in sight, and lines to each side. More of them cost refresh rate.
        let (rows, side) = if c < 0.75 { (3, 2) } else { (4, 3) };
        // Where new rows appear.
        let far = NEAR + rows as f32;
        let s = ctx.params.size();
        let tall = 0.75 + 0.35 * ctx.audio.bass.clamp(0.0, 1.0) + 0.45 * ctx.kick();

        // We follow the valley and look along it, leaning into its bends.
        let eye = self.travel + NEAR;
        let (mid, slope) = valley(eye);
        let bend = valley(eye + 2.0).1 - slope;
        let (sin, cos) = (-(0.25 + 0.6 * ctx.params.rotation().abs()) * bend).clamp(-0.6, 0.6).sin_cos();
        let horizon = 0.15;
        let turn = |x: f32, y: f32| (s * (x * cos - y * sin), s * (x * sin + y * cos));
        // `z` rows ahead of us (NEAR = at our feet), `x` from the valley's
        // middle there, `y` above its floor. Still without our lean.
        let project = |x: f32, y: f32, z: f32| {
            let shift = valley(self.travel + z).0 - mid - slope * (z - NEAR);
            ((x + shift) / z * 1.25, horizon + (y - EYE) / z * 1.25)
        };
        let shade = |z: f32| ctx.color(0.05 * (z - NEAR)).scaled(1.0 - 0.13 * (z - NEAR));

        let mut strokes = Vec::new();
        let mut outline = Outline::new();
        let mut show = |line: &[P], color: Rgb| {
            let leaning: Vec<P> = line.iter().map(|&(x, y)| turn(x, y)).collect();
            draw(&mut strokes, &leaning, color);
        };
        // The lines along the flight, one list of visible pieces for each.
        let mut along: Vec<Vec<Vec<P>>> = vec![Vec::new(); 2 * side as usize + 1];
        // From our feet to the horizon, so that each ridge hides what is
        // behind it. `before` is the row in front.
        let mut before: Vec<P> = (-side..=side).map(|j| project(j as f32 * SPACING, height(j, row as u32) * tall, NEAR)).collect();
        for i in 0..rows {
            let z = NEAR + (i + 1) as f32 - phase;
            // Mountains grow out of the horizon.
            let up = tall * ((far - z) * 0.7).clamp(0.0, 1.0);
            let world = (row as u32 + i as u32 + 1) % LOOP as u32;
            let ridge: Vec<P> = (-side..=side).map(|j| project(j as f32 * SPACING, height(j, world) * up, z)).collect();
            // Lines along the flight, up to this ridge.
            for ((pieces, &a), &b) in along.iter_mut().zip(&before).zip(&ridge) {
                for run in outline.visible(&[a, b]) {
                    // One line as long as it stays in sight: every break
                    // costs the laser a jump.
                    match pieces.last_mut() {
                        Some(last) if last.last() == run.first() => last.extend_from_slice(&run[1..]),
                        _ => pieces.push(run),
                    }
                }
            }
            let fade = ((far - z) * 2.0).clamp(0.0, 1.0) * ((z - NEAR) * 4.0).clamp(0.0, 1.0);
            let mut line = ridge.clone();
            if i % 2 == 1 {
                line.reverse();
            }
            // Hardly visible lines take the laser as long as bright ones.
            if fade > 0.08 {
                for run in outline.visible(&line) {
                    show(&run, shade(z).scaled(fade));
                }
            }
            outline.add(&ridge);
            before = ridge;
        }
        for (n, mut pieces) in along.into_iter().enumerate() {
            // To and fro here as well.
            if n % 2 == 1 {
                pieces.reverse();
                pieces.iter_mut().for_each(|p| p.reverse());
            }
            for piece in pieces {
                show(&piece, shade(NEAR + 1.0));
            }
        }
        // The sun behind it all: a half circle on the horizon.
        if c >= 0.5 {
            let r = 0.32 * (1.0 + 0.2 * ctx.kick());
            let x = -slope * 0.8;
            let arc: Vec<P> = (0..=14).map(|i| (i as f32 / 14.0 * TAU / 2.0).sin_cos()).map(|(up, along)| (x + r * along, horizon + r * up)).collect();
            for run in outline.visible(&arc) {
                show(&run, ctx.color(0.45));
            }
        }
        strokes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_cut_at_the_picture_edge() {
        assert_eq!(clip((-3.0, 0.0), (3.0, 0.0)), Some(((-1.0, 0.0), (1.0, 0.0))));
        assert_eq!(clip((-0.5, 0.2), (0.5, 0.2)), Some(((-0.5, 0.2), (0.5, 0.2))));
        assert_eq!(clip((2.0, -1.0), (2.0, 1.0)), None);
        assert_eq!(clip((0.0, 3.0), (3.0, 0.0)), None, "past the corner");
    }

    #[test]
    fn a_line_that_leaves_and_comes_back_is_two() {
        let mut strokes = Vec::new();
        draw(&mut strokes, &[(-0.5, 0.0), (0.0, 2.0), (0.5, 0.0)], Rgb::new(1.0, 1.0, 1.0));
        assert_eq!(strokes.len(), 2);
    }

    #[test]
    fn a_mountain_hides_what_is_behind_it() {
        let mut outline = Outline::new();
        assert_eq!(outline.visible(&[(-1.0, 0.0), (1.0, 0.0)]).len(), 1);
        outline.add(&[(-0.5, -0.5), (0.0, 0.5), (0.5, -0.5)]);
        let runs = outline.visible(&[(-1.0, 0.0), (1.0, 0.0)]);
        assert_eq!(runs.len(), 2, "left and right of the mountain");
        assert!((runs[0].last().unwrap().0 + 0.25).abs() < 0.03 && (runs[1][0].0 - 0.25).abs() < 0.03);
    }

    #[test]
    fn the_landscape_repeats_without_a_seam() {
        for z in [0.0, 3.5] {
            assert!((valley(z).0 - valley(z + LOOP).0).abs() < 0.02);
        }
    }

    /// Every piece too many costs the laser a jump, and with it refresh rate.
    #[test]
    fn a_line_inside_the_picture_stays_in_one_piece() {
        let line: Vec<P> = (0..500).map(|i| i as f32 * 0.137).map(|a| (0.9 * (a * 1.7).sin(), 0.9 * a.cos())).collect();
        let mut strokes = Vec::new();
        draw(&mut strokes, &line, Rgb::from_hue(0.5));
        assert_eq!(strokes.len(), 1);
        assert_eq!(strokes[0].points, line);
    }
}
