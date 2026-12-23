//! A neon wireframe arena in 3D: runners race over a floor grid and pull
//! walls of light behind them, turning at right angles on the beat, while
//! the camera circles the scene.

use std::collections::VecDeque;

use crate::effects::{Effect, EffectCtx};
use crate::laser::Stroke;
use crate::matrix::{hash, tick};

/// The arena reaches from -HALF to HALF grid cells on both floor axes.
const HALF: i32 = 3;
/// Length of a wall in grid cells.
const TRAIL: usize = 7;
const RUNNERS: usize = 3;

type Node = (i32, i32);

/// One runner: the grid nodes its wall still covers, and where it is going.
struct Runner {
    /// Oldest first; the last one is the node the runner left most recently.
    nodes: VecDeque<Node>,
    next: Node,
    /// Way from the last node to `next`, 0..1.
    progress: f32,
    turn_due: bool,
    steps: u32,
}

impl Runner {
    fn new(i: usize) -> Self {
        // They start on different lines, heading in different directions.
        let (at, next) = match i {
            0 => ((-HALF, -2), (-HALF + 1, -2)),
            1 => ((HALF, 2), (HALF - 1, 2)),
            _ => ((0, HALF), (0, HALF - 1)),
        };
        Self { nodes: VecDeque::from([at]), next, progress: 0.0, turn_due: false, steps: 0 }
    }

    fn at(&self) -> Node {
        *self.nodes.back().expect("a runner always has a node")
    }

    /// Arrives at `next` and picks the node after it. `taken` says which
    /// nodes other walls cover.
    fn arrive(&mut self, id: u32, taken: &dyn Fn(Node) -> bool) {
        let from = self.at();
        let here = self.next;
        let dir = (here.0 - from.0, here.1 - from.1);
        self.nodes.push_back(here);
        if self.nodes.len() > TRAIL + 1 {
            self.nodes.pop_front();
        }
        self.steps += 1;

        let h = hash(id, self.steps, 0x7e0);
        let (left, right) = ((-dir.1, dir.0), (dir.1, -dir.0));
        let sides = if h & 1 == 0 { [left, right] } else { [right, left] };
        // Straight on by default; a turn on its beat and now and then.
        let wants_turn = self.turn_due || (h >> 4).is_multiple_of(9);
        let order = if wants_turn { [sides[0], sides[1], dir] } else { [dir, sides[0], sides[1]] };
        let inside = |d: Node| (here.0 + d.0).abs() <= HALF && (here.1 + d.1).abs() <= HALF;
        let free = |d: Node| {
            let to = (here.0 + d.0, here.1 + d.1);
            inside(d) && !self.nodes.contains(&to) && !taken(to)
        };
        // Boxed in by walls: cross one rather than stop.
        let go = order.into_iter().find(|&d| free(d)).or_else(|| order.into_iter().find(|&d| inside(d)));
        let go = go.expect("a node inside the arena has a neighbour that is not behind us");
        if go != dir {
            self.turn_due = false;
        }
        self.next = (here.0 + go.0, here.1 + go.1);
    }

    /// The wall's foot on the floor, from its tail to the runner, with the
    /// distance from the tail for every point.
    fn foot(&self) -> Vec<(f32, f32, f32)> {
        let f = self.progress;
        let lerp = |a: Node, b: Node| (a.0 as f32 + (b.0 - a.0) as f32 * f, a.1 as f32 + (b.1 - a.1) as f32 * f);
        let full = self.nodes.len() > TRAIL;
        let mut pts = Vec::with_capacity(self.nodes.len() + 2);
        // A full-length wall pulls its tail in as fast as the runner moves.
        pts.push(if full { lerp(self.nodes[0], self.nodes[1]) } else { (self.nodes[0].0 as f32, self.nodes[0].1 as f32) });
        for (i, &(x, z)) in self.nodes.iter().enumerate().skip(1) {
            pts.push((x as f32, z as f32));
            // Where the wall has reached its full height, one cell from the tail.
            if full && i == 1 {
                pts.push(lerp(self.nodes[1], self.nodes[2]));
            }
        }
        pts.push(lerp(self.at(), self.next));
        let mut far = 0.0;
        let mut out = Vec::with_capacity(pts.len());
        for (i, &(x, z)) in pts.iter().enumerate() {
            if i > 0 {
                far += (x - pts[i - 1].0).abs() + (z - pts[i - 1].1).abs();
            }
            out.push((x, z, far));
        }
        out
    }
}

/// Runners on a floor grid with walls of light behind them, seen from a
/// circling camera.
pub struct LightTrails {
    runners: Vec<Runner>,
    orbit: f32,
    last_time: f32,
    last_beat: u64,
}

impl Default for LightTrails {
    fn default() -> Self {
        Self { runners: (0..RUNNERS).map(Runner::new).collect(), orbit: 0.6, last_time: 0.0, last_beat: 0 }
    }
}

impl LightTrails {
    fn advance(&mut self, cells: f32) {
        for i in 0..self.runners.len() {
            self.runners[i].progress += cells;
            while self.runners[i].progress >= 1.0 {
                self.runners[i].progress -= 1.0;
                let (before, rest) = self.runners.split_at_mut(i);
                let (runner, after) = rest.split_first_mut().expect("index in range");
                let taken = |n: Node| before.iter().chain(after.iter()).any(|o| o.next == n || o.nodes.contains(&n));
                runner.arrive(i as u32, &taken);
            }
        }
    }
}

impl Effect for LightTrails {
    fn name(&self) -> &'static str {
        "Lichtbahnen"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        // Camera: this far from the middle, looking down at this angle.
        const DISTANCE: f32 = 7.5;
        const PITCH: f32 = 0.66;
        let dt = tick(&mut self.last_time, ctx.time);
        if ctx.audio.beat_count != self.last_beat {
            self.last_beat = ctx.audio.beat_count;
            // One runner turns per beat, in turn.
            let n = self.runners.len();
            self.runners[(self.last_beat % n as u64) as usize].turn_due = true;
        }
        self.advance((dt * ctx.params.speed() * 3.0 * (1.0 + 0.8 * ctx.kick())).min(0.9));
        self.orbit += dt * ctx.params.rotation() * 0.35;

        let s = ctx.params.size();
        let (oc, os) = (self.orbit.cos(), self.orbit.sin());
        let (pc, ps) = (PITCH.cos(), PITCH.sin());
        // The arena's corners sweep a circle; this keeps it in the picture
        // from every side.
        let reach = HALF as f32 * std::f32::consts::SQRT_2;
        let focal = 0.97 * s * (DISTANCE * DISTANCE - (reach * pc).powi(2)).sqrt() / reach;
        let project = |x: f32, y: f32, z: f32| {
            let (x, z) = (x * oc - z * os, x * os + z * oc);
            let depth = DISTANCE + z * pc - y * ps;
            (focal * x / depth, focal * (y * pc + z * ps) / depth + 0.27 * s)
        };

        let c = ctx.params.complexity();
        let lines: &[f32] = if c < 0.25 {
            &[]
        } else if c < 0.5 {
            &[0.0]
        } else {
            &[-1.0, 1.0]
        };
        let shown = if c < 0.75 { 2 } else { RUNNERS };
        let half = HALF as f32;

        let mut strokes = Vec::new();
        // Steady colours: the runners keep theirs through the auto mode's
        // colour changes.
        let floor = ctx.steady_color(0.08).scaled(0.45);
        let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
        strokes.push(Stroke::closed(corners.iter().map(|&(x, z)| project(x, 0.0, z)).collect(), floor));
        for (i, &at) in lines.iter().enumerate() {
            let (a, b) = if i % 2 == 0 { (-half, half) } else { (half, -half) };
            strokes.push(Stroke::open(vec![project(at, 0.0, a), project(at, 0.0, b)], floor.scaled(0.7)));
            strokes.push(Stroke::open(vec![project(b, 0.0, at), project(a, 0.0, at)], floor.scaled(0.7)));
        }

        let height = 0.8 + 0.3 * ctx.kick();
        for (i, runner) in self.runners.iter().take(shown).enumerate() {
            let foot = runner.foot();
            if foot.last().is_none_or(|p| p.2 < 0.2) {
                continue;
            }
            // Along the floor to the runner, up, and back along the top,
            // which sinks to the floor at the tail.
            let mut pts: Vec<_> = foot.iter().map(|&(x, z, _)| project(x, 0.0, z)).collect();
            pts.extend(foot.iter().skip(1).rev().map(|&(x, z, far)| project(x, height * far.min(1.0), z)));
            strokes.push(Stroke::closed(pts, ctx.steady_color(i as f32 / shown as f32)));
        }
        strokes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AudioFeatures;
    use crate::effects::{Look, Params};
    use crate::font::TextLayouts;
    use crate::safety::{SafetyConfig, SafetyStage, SafetyStatus, Zone};

    /// These tests look at the pictures, not at the zone.
    const FULL: Zone = Zone { x0: -1.0, y0: -1.0, x1: 1.0, y1: 1.0 };
    use crate::scan::{ScanConfig, Scanner};
    use crate::svg::Artwork;

    #[test]
    fn runners_stay_on_the_grid_and_never_turn_back() {
        let mut effect = LightTrails::default();
        for step in 0..4000 {
            if step % 9 == 0 {
                effect.runners.iter_mut().for_each(|r| r.turn_due = true);
            }
            effect.advance(0.35);
            for r in &effect.runners {
                let (at, next) = (r.at(), r.next);
                assert!(next.0.abs() <= HALF && next.1.abs() <= HALF, "left the arena at {next:?}");
                assert_eq!((next.0 - at.0).abs() + (next.1 - at.1).abs(), 1, "one cell at a time");
                if r.nodes.len() > 1 {
                    assert_ne!(next, r.nodes[r.nodes.len() - 2], "turned back");
                }
                assert!(r.nodes.len() <= TRAIL + 1);
            }
        }
    }

    #[test]
    fn a_wall_is_measured_from_its_tail() {
        let mut effect = LightTrails::default();
        effect.advance(0.5);
        for _ in 0..40 {
            effect.advance(0.9);
            for r in &effect.runners {
                let foot = r.foot();
                assert_eq!(foot[0].2, 0.0);
                assert!(foot.windows(2).all(|w| w[1].2 >= w[0].2), "distances grow: {foot:?}");
                if r.nodes.len() > TRAIL {
                    assert!((foot.last().unwrap().2 - TRAIL as f32).abs() < 1e-4, "a full wall is {TRAIL} cells long");
                    assert!((foot[1].2 - 1.0).abs() < 1e-4 || (foot[2].2 - 1.0).abs() < 1e-4, "has a point one cell in");
                }
            }
        }
    }

    /// At every size and complexity: in range, safe, never cut.
    #[test]
    fn the_arena_fits_the_picture_and_the_budget() {
        let text = TextLayouts::default();
        let art = Artwork::default();
        for (complexity, size) in [(0.1, 1.0), (0.4, 0.6), (0.6, 1.0), (0.9, 1.0), (0.9, 0.0)] {
            let mut params = Params::default();
            params.0[0] = size;
            params.0[3] = complexity;
            params.0[5] = 1.0;
            let mut effect = LightTrails::default();
            let mut scanner = Scanner::new(ScanConfig::default());
            let mut safety = SafetyStage::with_zone(SafetyConfig::default(), FULL);
            for step in 0..1800u64 {
                let audio = AudioFeatures { beat_count: step / 30, beat_phase: (step % 30) as f32 / 30.0, bpm: 120.0, ..AudioFeatures::busy() };
                let ctx = EffectCtx {
                    time: step as f32 / 60.0,
                    audio: &audio,
                    params: &params,
                    beat_pulse: 1.0 - (step % 30) as f32 / 30.0,
                    bar_pulse: 0.0,
                    hue_shift: 0.0,
                    text: &text,
                    art: &art,
                    look: Look::Colorful,
                };
                let strokes = effect.render(&ctx);
                assert!(strokes.iter().flat_map(|s| &s.points).all(|&(x, y)| x.abs() <= 1.0 && y.abs() <= 1.0), "step {step}");
                let pts = scanner.scan(&strokes);
                assert!(pts.len() < 1500, "step {step}: the picture would be cut");
                assert_eq!(safety.apply(pts).report().status, SafetyStatus::Ok, "step {step}");
            }
        }
    }
}
