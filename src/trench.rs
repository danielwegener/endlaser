//! An attack run in 3D, in the look of old vector arcade games: towards a
//! wireframe sphere, down into the trench around it, a missile into the shaft
//! at the trench's end, and a bang. Then it starts again.
//!
//! The whole flight is a script of 32 steps, normally one per beat. Every
//! picture is worked out from the current step alone (see `Clock`), so the
//! flight always stays in time with the music.

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::effects::{Effect, EffectCtx};
use crate::flight::draw;
use crate::laser::{Rgb, Stroke};
use crate::matrix::hash;

// The script. A bar's first beat falls on every fourth step.
/// The flight levels out between the trench's walls.
const IN_TRENCH: f32 = 14.0;
/// The targeting frame appears.
const AIM: f32 = 21.0;
/// The missile leaves.
const SHOT: f32 = 24.0;
/// It drops into the shaft, and we pull up.
const HIT: f32 = 26.0;
/// The sphere bursts.
const BANG: f32 = 28.0;
/// The next sphere appears in the distance.
const NEXT: f32 = 31.0;
const LOOP: f32 = 32.0;

/// Distance between two ribs of the trench. We pass one on every step.
const RIB: f32 = 1.5;
/// Half the trench's width, and its depth.
const HALF: f32 = 0.5;
const DEPTH: f32 = 0.8;
/// The sphere's radius: 24 ribs reach around it once.
const RADIUS: f32 = 24.0 * RIB / TAU;
/// Close to the surface the sphere swells to this, so that we can see far.
const FLAT: f32 = 90.0;
/// The end wall with the shaft, in ribs flown.
const END: f32 = 27.4;
/// How far we see inside the trench.
const FAR: f32 = 7.0;
/// Lower than this above the surface we count as inside the trench.
const LOW: f32 = 0.25;
/// Nothing closer to the camera than this is drawn.
const NEAR: f32 = 0.15;

type P = (f32, f32);
/// A place on the sphere: sideways from the trench's middle, above the
/// surface, and ahead of us, the first and last measured along the surface.
type Place = (f32, f32, f32);

/// 0 up to `from`, 1 after `to`, and a smooth way between them.
fn smooth(x: f32, from: f32, to: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A smooth curve through the given (step, value) pairs. It never swings
/// past them, and stays flat before the first and after the last.
fn keys(t: f32, k: &[P]) -> f32 {
    let last = k.len() - 1;
    if t <= k[0].0 {
        return k[0].1;
    }
    if t >= k[last].0 {
        return k[last].1;
    }
    let slope = |i: usize| (k[i + 1].1 - k[i].1) / (k[i + 1].0 - k[i].0);
    // The steepness at a key: between both sides, flat at a turning point.
    let steep = |i: usize| match i {
        0 => slope(0),
        i if i == last => slope(last - 1),
        i if slope(i - 1) * slope(i) <= 0.0 => 0.0,
        i => 2.0 * slope(i - 1) * slope(i) / (slope(i - 1) + slope(i)),
    };
    let i = (0..last).rfind(|&i| t >= k[i].0).unwrap_or(0);
    let wide = k[i + 1].0 - k[i].0;
    let u = (t - k[i].0) / wide;
    let (u2, u3) = (u * u, u * u * u);
    k[i].1 * (2.0 * u3 - 3.0 * u2 + 1.0) + k[i + 1].1 * (3.0 * u2 - 2.0 * u3) + wide * (steep(i) * (u3 - 2.0 * u2 + u) + steep(i + 1) * (u3 - u2))
}

/// Counts the music's beats into steps of the script.
#[derive(Default)]
struct Clock {
    /// The step at the last beat, 0..LOOP.
    step: f32,
    /// Steps per beat: a half, one or two.
    rate: f32,
    /// How often the script has started over.
    round: u32,
    beat: u64,
    /// When it was last asked. None before the first time.
    last_time: Option<f32>,
}

impl Clock {
    /// The step right now.
    fn now(&mut self, ctx: &EffectCtx) -> f32 {
        let speed = ctx.params.speed();
        let wanted = if speed < 0.45 { 0.5 } else if speed < 1.45 { 1.0 } else { 2.0 };
        let (beat, bar_beat) = (ctx.audio.beat_count, ctx.audio.bar_beat as f32);
        let running = self.last_time.is_some_and(|last| (0.0..0.5).contains(&(ctx.time - last)));
        self.last_time = Some(ctx.time);
        if !running {
            // Just switched on. Start so that the script is through when the
            // auto mode moves on: that way it always gets to see the bang.
            self.rate = wanted;
            let steps = (ctx.params.bars_per_change() * 4) as f32 * wanted;
            self.step = (LOOP - steps.min(LOOP) + bar_beat * wanted) % LOOP;
        } else if beat != self.beat {
            let step = self.step + (beat.wrapping_sub(self.beat) % 1024) as f32 * self.rate;
            self.round = self.round.wrapping_add((step / LOOP) as u32);
            self.step = step % LOOP;
            if bar_beat == 0.0 {
                // The analysis sometimes changes its mind about where a bar
                // starts. Follow while the sphere is still far away.
                let bar = 4.0 * self.rate;
                if self.step < 6.0 {
                    self.step = (self.step / bar).round() * bar;
                }
                // A new speed starts where bars fit the script at any speed.
                if self.step % 8.0 == 0.0 {
                    self.rate = wanted;
                }
            }
        }
        self.beat = beat;
        // Faster right after the beat, slower before the next one.
        let phase = ctx.audio.beat_phase.clamp(0.0, 1.0);
        let push = 0.45 * ctx.params.reaction();
        (self.step + self.rate * (phase + push * phase * (1.0 - phase))) % LOOP
    }
}

/// Something in the trench that we have to dodge.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Obstacle {
    TowerLeft,
    TowerRight,
    BeamAbove,
    BeamBelow,
}

impl Obstacle {
    /// The ribs that have one.
    const RIBS: [f32; 4] = [15.0, 17.0, 19.0, 21.0];

    /// All four in every round, in changing order.
    fn at(n: usize, round: u32) -> Self {
        let h = hash(round, 0x7e, 0x51) as usize;
        let turn = if h & 4 == 0 { n } else { 4 - n };
        [Self::TowerLeft, Self::BeamAbove, Self::TowerRight, Self::BeamBelow][(h + turn) % 4]
    }

    /// Left, right, bottom and top edge.
    fn sides(self) -> (f32, f32, f32, f32) {
        match self {
            Self::TowerLeft => (-HALF, -0.04, -DEPTH, -0.12),
            Self::TowerRight => (0.04, HALF, -DEPTH, -0.12),
            Self::BeamAbove => (-HALF, HALF, -0.36, -0.1),
            Self::BeamBelow => (-HALF, HALF, -DEPTH, -0.48),
        }
    }

    /// Where we fly past it: a shift sideways and upwards.
    fn dodge(self) -> P {
        match self {
            Self::TowerLeft => (0.26, 0.0),
            Self::TowerRight => (-0.26, 0.0),
            Self::BeamAbove => (0.0, -0.17),
            Self::BeamBelow => (0.0, 0.2),
        }
    }
}

/// The camera at one moment.
struct View {
    radius: f32,
    /// Above the surface; below 0 inside the trench.
    height: f32,
    /// Sideways from the trench's middle.
    side: f32,
    /// Sine and cosine of: how far we stand beside the trench, seen from the
    /// sphere's middle; the look up or down; the lean.
    beside: P,
    pitch: P,
    roll: P,
    focal: f32,
}

impl View {
    fn at(step: f32, round: u32, ctx: &EffectCtx) -> Self {
        // After the bang we are back where the next approach starts.
        let t = if step >= BANG { step - LOOP } else { step };
        // Heights above the trench's floor, on a logarithmic scale: from far
        // away the sphere grows evenly.
        let above = keys(t, &[(-1.0, 4.7), (0.0, 4.2), (7.0, 2.15), (9.5, 1.3), (12.0, 0.45), (IN_TRENCH, -0.87), (HIT - 0.3, -0.87), (HIT + 0.7, 0.4), (BANG, 2.35)]).exp();
        let radius = keys(t, &[(8.0, RADIUS.ln()), (13.0, FLAT.ln()), (HIT, FLAT.ln()), (BANG, RADIUS.ln())]).exp();
        let pitch = keys(t, &[(6.0, -FRAC_PI_2), (9.5, -1.0), (12.0, -0.5), (IN_TRENCH, -0.1), (HIT - 0.3, -0.07), (HIT + 0.7, -0.6), (BANG, -FRAC_PI_2)]);
        let beside = keys(t, &[(-1.0, 0.75), (5.0, 0.6), (9.0, 0.0)]);
        let roll = keys(step, &[(0.0, 0.9), (4.0, 0.7), (9.5, 0.0), (HIT, 0.0), (BANG, -0.4), (LOOP, 0.9)]);
        let (mut side, mut lift) = (0.0, 0.0);
        for (n, rib) in Obstacle::RIBS.into_iter().enumerate() {
            let near = 1.0 - smooth((step - rib).abs(), 0.3, 1.2);
            let (x, y) = Obstacle::at(n, round).dodge();
            side += x * near;
            lift += y * near;
        }
        // The rotation knob: how far we lean when we dodge, and which way the
        // sphere is tilted.
        let knob = ctx.params.rotation();
        let lean = side * (0.6 + 1.6 * knob.abs()) + roll * if knob < 0.0 { -1.0 } else { 1.0 };
        Self {
            radius,
            height: above - DEPTH + lift,
            side,
            beside: beside.sin_cos(),
            pitch: pitch.sin_cos(),
            roll: lean.sin_cos(),
            focal: 1.25 * (1.0 + 0.06 * ctx.kick()),
        }
    }

    /// Turns a direction so that it is measured from us: to the right, up,
    /// and straight ahead.
    fn turned(&self, (x, y, z): Place) -> Place {
        let ((ps, pc), (rs, rc)) = (self.pitch, self.roll);
        let up = y * pc - z * ps;
        (x * rc - up * rs, x * rs + up * rc, y * ps + z * pc)
    }

    /// A place on the sphere as we see it, and whether the sphere hides it
    /// (then the last number is below 0).
    fn see(&self, (x, y, z): Place) -> (Place, f32) {
        let r = self.radius + y;
        let ((xs, xc), (zs, zc)) = ((x / self.radius).sin_cos(), (z / self.radius).sin_cos());
        let (bs, bc) = self.beside;
        let (px, py) = (r * xs, r * xc * zc);
        let (px, py) = (px * bc - py * bs, px * bs + py * bc);
        let eye = self.radius + self.height;
        let seen = if self.height > y + LOW { py * eye / (r * r) - 1.0 } else { 1.0 };
        (self.turned((px - self.side, py - eye, r * xc * zs)), seen)
    }

    /// How far around the sphere we can see, along its surface.
    fn horizon(&self) -> f32 {
        self.radius * (self.radius / (self.radius + self.height.max(0.0))).acos()
    }

    /// The sphere's size in the picture.
    fn size(&self) -> f32 {
        let eye = self.radius + self.height.max(0.01);
        self.focal * self.radius / (eye * eye - self.radius * self.radius).sqrt()
    }

    fn flat(&self, (x, y, depth): Place) -> P {
        (self.focal * x / depth, self.focal * y / depth)
    }

    /// Adds a line given in directions from us, without the part behind us.
    fn line(&self, strokes: &mut Vec<Stroke>, line: &[Place], color: Rgb) {
        let mut run: Vec<P> = Vec::new();
        for pair in line.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a.2 < NEAR && b.2 < NEAR {
                continue;
            }
            let cut = |a: Place, b: Place| if a.2 < NEAR { between(a, b, (NEAR - a.2) / (b.2 - a.2)) } else { a };
            let (from, to) = (self.flat(cut(a, b)), self.flat(cut(b, a)));
            if run.last() != Some(&from) {
                draw(strokes, &run, color);
                run = vec![from];
            }
            run.push(to);
        }
        draw(strokes, &run, color);
    }

    /// Adds a line on the sphere, without the part that the sphere hides.
    fn trace(&self, strokes: &mut Vec<Stroke>, line: &[Place], color: Rgb) {
        let mut run = Vec::new();
        for pair in line.windows(2) {
            let ((a, sees_a), (b, sees_b)) = (self.see(pair[0]), self.see(pair[1]));
            let edge = || self.see(between(pair[0], pair[1], sees_a / (sees_a - sees_b))).0;
            match (sees_a > 0.0, sees_b > 0.0) {
                (false, false) => continue,
                (false, true) => run = vec![edge(), b],
                (true, sees) => {
                    if run.is_empty() {
                        run.push(a);
                    }
                    run.push(if sees { b } else { edge() });
                    if !sees {
                        self.line(strokes, &std::mem::take(&mut run), color);
                    }
                }
            }
        }
        self.line(strokes, &run, color);
    }
}

fn between(a: Place, b: Place, t: f32) -> Place {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

/// A straight way from `a` to `b` in `n` parts, so that it can follow the
/// sphere's curve.
fn way(a: Place, b: Place, n: usize) -> Vec<Place> {
    (0..=n).map(|i| between(a, b, i as f32 / n as f32)).collect()
}

/// A ring with eight corners across the trench's middle.
fn octagon(r: f32, z: f32) -> Vec<Place> {
    (0..=8).map(|i| (i as f32 + 0.5) / 8.0 * TAU).map(|a| (r * a.cos(), r * a.sin() - DEPTH / 2.0, z)).collect()
}

/// An ellipse, turned by `turn`; `slim` 1 is a circle.
fn ring(r: f32, slim: f32, turn: f32, from: f32, to: f32) -> Vec<P> {
    let n = ((to - from) * 40.0).ceil() as usize;
    let (s, c) = turn.sin_cos();
    (0..=n)
        .map(|i| ((from + (to - from) * i as f32 / n as f32) * TAU).sin_cos())
        .map(|(y, x)| (r * (x * c - slim * y * s), r * (x * s + slim * y * c)))
        .collect()
}

/// Puts the lines into an order with short dark ways between them, turning
/// some around. Every jump costs the laser time.
fn short_ways(mut strokes: Vec<Stroke>) -> Vec<Stroke> {
    let mut sorted = Vec::with_capacity(strokes.len());
    let mut at = (0.0, 0.0);
    let far = |a: P, b: P| (a.0 - b.0).hypot(a.1 - b.1);
    while !strokes.is_empty() {
        let reach = |s: &Stroke| (far(at, s.points[0]), far(at, s.points[s.points.len() - 1]));
        let near = |s: &Stroke| reach(s).0.min(reach(s).1);
        let next = (0..strokes.len()).min_by(|&a, &b| near(&strokes[a]).total_cmp(&near(&strokes[b]))).unwrap_or(0);
        let turn = reach(&strokes[next]).1 < reach(&strokes[next]).0;
        let mut stroke = strokes.swap_remove(next);
        if turn {
            stroke.points.reverse();
        }
        at = stroke.points[stroke.points.len() - 1];
        sorted.push(stroke);
    }
    sorted
}

/// Towards a sphere, into its trench, a missile into the shaft, a bang, and
/// again. The speed knob picks how many beats that takes: 64, 32 or 16.
#[derive(Default)]
pub struct TrenchRun {
    clock: Clock,
}

impl Effect for TrenchRun {
    fn name(&self) -> &'static str {
        "Grabenflug"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let step = self.clock.now(ctx);
        let round = self.clock.round;
        let view = View::at(step, round, ctx);
        let mut strokes = Vec::new();
        stars(&mut strokes, &view, &View::at((step - 0.12).max(0.0), round, ctx), ctx);
        if !(BANG..NEXT).contains(&step) {
            sphere(&mut strokes, &view, step, ctx);
        }
        if (9.0..BANG).contains(&step) {
            trench(&mut strokes, &view, step, round, ctx);
        }
        if (AIM..HIT + 1.0).contains(&step) {
            attack(&mut strokes, &view, step, ctx);
        }
        if step >= BANG {
            bang(&mut strokes, step - BANG, round, ctx);
        }
        // The size knob makes the whole picture smaller, up to its edge.
        let s = (ctx.params.size() + 0.17).min(1.0);
        strokes.iter_mut().flat_map(|stroke| &mut stroke.points).for_each(|p| *p = (p.0 * s, p.1 * s));
        // Hardly visible lines take the laser as long as bright ones.
        let least = 0.1 * ctx.params.brightness();
        strokes.retain(|stroke| stroke.color.r.max(stroke.color.g).max(stroke.color.b) > least);
        short_ways(strokes)
    }
}

/// Stars that stand still in the sky; as we turn they become dashes.
fn stars(strokes: &mut Vec<Stroke>, view: &View, before: &View, ctx: &EffectCtx) {
    // From inside the trench the sky stays dark.
    let light = smooth(view.height, 0.2, 2.0);
    if light < 0.1 {
        return;
    }
    let count = if ctx.params.complexity() < 0.55 { 40 } else { 70 };
    let eye = view.radius + view.height;
    let limb = (1.0 - (view.radius / eye).powi(2)).sqrt();
    for i in 0..count {
        let part = |n: u32| (hash(i, n, 0x57a) & 0xffff) as f32 / 65_535.0;
        let (y, (s, c)) = (part(0) * 2.0 - 1.0, (part(1) * TAU).sin_cos());
        let flat = (1.0 - y * y).sqrt();
        // Behind the sphere, which is right below us.
        if -y > limb - 0.02 {
            continue;
        }
        let star = (flat * c, y, flat * s);
        let (now, was) = (view.turned(star), before.turned(star));
        if now.2 < 0.3 || was.2 < 0.3 {
            continue;
        }
        let (a, b) = (view.flat(now), before.flat(was));
        let long = (b.0 - a.0).hypot(b.1 - a.1);
        // At least a short dash, at most a streak.
        let b = if long < 0.03 { (a.0 + 0.03, a.1) } else { (a.0 + (b.0 - a.0) / long * long.min(0.2), a.1 + (b.1 - a.1) / long * long.min(0.2)) };
        if a.0.abs().max(a.1.abs()) < 0.96 {
            draw(strokes, &[a, b], ctx.color(0.1 * part(2)).scaled(light * (0.35 + 0.4 * part(3))));
        }
    }
}

/// From how close by we are to look into the trench, 0 to 1.
fn looks_in(view: &View) -> f32 {
    1.0 - smooth(view.height, 1.2, 4.0)
}

/// Every so many ribs a line runs around the whole sphere.
fn long_ribs(ctx: &EffectCtx) -> i32 {
    if ctx.params.complexity() < 0.55 { 3 } else { 2 }
}

/// After the hit the glow of the shaft spreads: a change of colour.
fn heat(step: f32) -> f32 {
    if step < BANG { 0.5 * smooth(step, HIT, BANG) } else { 0.0 }
}

/// The sphere's outline, or the horizon when we are close, and the lines on
/// its surface.
fn sphere(strokes: &mut Vec<Stroke>, view: &View, step: f32, ctx: &EffectCtx) {
    let c = ctx.params.complexity();
    let dawn = if step >= NEXT { smooth(step, NEXT, LOOP) } else { 1.0 };
    // Below the surface there is none of this to see.
    let light = dawn * smooth(view.height, 0.0, 0.5);
    if light < 0.07 {
        return;
    }
    let heat = heat(step);
    let reach = view.horizon();
    let eye = view.radius + view.height;
    let (rim, down) = (view.radius * (reach / view.radius).sin(), view.radius * (reach / view.radius).cos() - eye);
    let circle: Vec<Place> = (0..=64)
        .map(|i| (i as f32 / 64.0 * TAU).sin_cos())
        .map(|(s, c)| view.turned((rim * s - view.side, down, rim * c)))
        .collect();
    view.line(strokes, &circle, ctx.color(heat).scaled(light));

    let detail = light * smooth(view.size(), 0.07, 0.2);
    let around = reach * 1.05;
    // Across the trench, every third rib. From close by they show its depth.
    let open = DEPTH * looks_in(view);
    let flown = step % 24.0;
    for rib in (-12..36).filter(|rib| rib % long_ribs(ctx) == 0) {
        let z = (rib as f32 - flown) * RIB;
        if z.abs() > around || z.abs() > 12.0 * RIB && view.radius < 2.0 * RADIUS {
            continue;
        }
        // They get lost before they run into the outline.
        let far = 1.0 - smooth(z.abs() / around, 0.3, 0.9);
        let wide = (around + view.beside.0 * view.radius).min(view.radius * 1.45);
        // One line from the far left to the far right, through the trench.
        let mut line = way((-wide, 0.0, z), (-HALF, 0.0, z), 12);
        line.extend([(-HALF, -open, z), (HALF, -open, z)]);
        line.extend(way((HALF, 0.0, z), (wide, 0.0, z), 12));
        view.trace(strokes, &line, ctx.color(0.12 + heat).scaled(0.8 * detail * far));
    }
    // Along the trench, to its left and right. Close by they would be outside
    // the picture most of the time.
    let beside = if c < 0.55 { 1.0 - smooth(view.size(), 1.0, 1.6) } else { 1.0 };
    let rows: &[f32] = if c < 0.25 { &[] } else if c < 0.75 { &[0.5] } else { &[0.33, 0.75] };
    for x in rows.iter().flat_map(|x| [-x * view.radius.min(9.0), x * view.radius.min(9.0)]) {
        view.trace(strokes, &way((x, 0.0, -around), (x, 0.0, around), 30), ctx.color(0.12 + heat).scaled(0.6 * detail * beside));
    }
    // The trench from outside: a double line, closed off at the end wall.
    if view.height < LOW {
        return;
    }
    let gate = (END - step) * RIB;
    let color = ctx.color(heat).scaled(detail);
    if step < IN_TRENCH {
        for x in [-HALF, HALF] {
            view.trace(strokes, &way((x, 0.0, -around), (x, 0.0, around), 30), color);
        }
    } else {
        for (from, to) in [(-around, gate), (around.max(gate + RIB), gate + RIB)] {
            let mut line = way((-HALF, 0.0, from), (-HALF, 0.0, to), 16);
            line.extend(way((HALF, 0.0, to), (HALF, 0.0, from), 16));
            view.trace(strokes, &line, color);
        }
    }
}

/// The inside of the trench: edges, floor, ribs, obstacles, and the end wall
/// with the shaft.
fn trench(strokes: &mut Vec<Stroke>, view: &View, step: f32, round: u32, ctx: &EffectCtx) {
    let c = ctx.params.complexity();
    // Only from close by one can look into it.
    let light = looks_in(view);
    let heat = heat(step);
    let gate = (END - step) * RIB;
    let far = FAR.min(gate);
    let shade = |z: f32| light * (1.0 - smooth(z, 0.55 * FAR, FAR)) * (1.0 - 0.07 * z.max(0.0));

    // Edges and floor lines, from behind us to where they get lost. There
    // each pair is joined: one line costs the laser less than two.
    let inside = view.height < LOW;
    let bass = ctx.audio.bass.clamp(0.0, 1.0);
    for x in [-HALF, HALF] {
        let mut line = way((x, -DEPTH, -1.0), (x, -DEPTH, far), 12);
        if inside {
            line.extend(way((x, 0.0, far), (x, 0.0, -1.0), 12));
        }
        view.trace(strokes, &line, ctx.color(heat).scaled(light));
        if c >= 0.75 {
            view.trace(strokes, &way((x, -DEPTH / 2.0, -1.0), (x, -DEPTH / 2.0, far), 12), ctx.color(0.06 + heat).scaled(0.5 * light));
        }
    }
    // Ribs: down one wall, across the floor and up the other. With the bass
    // the floor bulges.
    let bulge = -DEPTH + 0.14 * bass * (1.0 - smooth(view.height, 0.0, 0.5));
    for rib in step.floor() as i32..=(step + FAR / RIB) as i32 {
        let z = (rib as f32 - step) * RIB;
        // The next one is already mostly outside the picture when it goes.
        // From above, the long ones are there already.
        let drawn = view.height > 0.5 && rib % long_ribs(ctx) == 0;
        if z < far && z > 0.55 && view.height < 1.5 && !drawn {
            let line = [(-HALF, 0.0, z), (-HALF, -DEPTH, z), (0.0, bulge, z), (HALF, -DEPTH, z), (HALF, 0.0, z)];
            view.trace(strokes, &line, ctx.color(0.12 + heat).scaled(0.8 * light * smooth(z, 0.55, 0.95) * (1.0 - smooth(z, 2.5, 5.5))));
        }
    }
    for (n, rib) in Obstacle::RIBS.into_iter().enumerate() {
        let z = (rib - step) * RIB;
        if z > 0.0 && z < 0.65 * FAR {
            let what = Obstacle::at(n, round);
            let (x0, x1, y0, y1) = what.sides();
            let back = z + 0.5;
            let color = ctx.color(0.45).scaled(1.0 - smooth(z, 0.4 * FAR, 0.65 * FAR));
            view.trace(strokes, &[(x0, y0, z), (x1, y0, z), (x1, y1, z), (x0, y1, z), (x0, y0, z)], color);
            if z > 3.0 {
                continue;
            }
            // The side we fly past.
            let side = match what {
                Obstacle::TowerLeft => [(x1, y0, z), (x1, y0, back), (x1, y1, back), (x1, y1, z)],
                Obstacle::TowerRight => [(x0, y0, z), (x0, y0, back), (x0, y1, back), (x0, y1, z)],
                Obstacle::BeamAbove => [(x0, y0, z), (x0, y0, back), (x1, y0, back), (x1, y0, z)],
                Obstacle::BeamBelow => [(x0, y1, z), (x0, y1, back), (x1, y1, back), (x1, y1, z)],
            };
            view.trace(strokes, &side, color.scaled(0.7 * (1.0 - smooth(z, 2.0, 3.0))));
        }
    }
    if step > IN_TRENCH && gate < FAR {
        let light = shade(gate);
        for y in [-DEPTH, 0.0] {
            view.trace(strokes, &[(-HALF, y, gate), (HALF, y, gate)], ctx.color(heat).scaled(light));
        }
        // The shaft: rings that lead into the wall. After the hit light runs
        // out of it.
        let glow = if step > HIT { 1.0 } else { 0.6 + 0.4 * ctx.kick() };
        for deep in 0..2 {
            let color = ctx.color(0.45).scaled(light * glow * (1.0 - 0.3 * deep as f32));
            view.trace(strokes, &octagon(0.24, gate + 0.6 * deep as f32), color);
        }
    }
}

/// The targeting frame and the missile.
fn attack(strokes: &mut Vec<Stroke>, view: &View, step: f32, ctx: &EffectCtx) {
    let gate = (END - step) * RIB;
    if step < SHOT + 0.5 {
        // It closes in with a jerk on every beat.
        let sizes = [0.6, 0.38, 0.24, 0.17];
        let n = (step - AIM) as usize;
        let from = if n == 0 { 0.9 } else { sizes[n - 1] };
        let s = from + (sizes[n] - from) * smooth(step.fract(), 0.0, 0.35);
        let (x, y) = view.flat(view.see((0.0, -DEPTH / 2.0, gate)).0);
        let locked = step >= SHOT - 1.0;
        let color = ctx.color(if locked { 0.45 } else { 0.25 }).scaled(1.0 - smooth(step, SHOT, SHOT + 0.5));
        for side in [-1.0, 1.0] {
            draw(strokes, &[(0.55, 1.0), (1.0, 0.6), (1.0, -0.6), (0.55, -1.0)].map(|(u, v)| (x + side * u * s, y + v * s)), color);
        }
    }
    if (SHOT..HIT).contains(&step) {
        let u = (step - SHOT) / (HIT - SHOT);
        // From below us, in a bow, into the shaft.
        let spot = |u: f32| {
            let u = u.clamp(0.0, 1.0);
            (0.0, -0.66 + 0.26 * u + 0.38 * (u * TAU / 2.0).sin(), 0.7 + (gate + 0.6 - 0.7) * u.powf(1.4))
        };
        let (_, y, z) = spot(u);
        // It shrinks more slowly than it should, or we would lose sight of it.
        let k = 0.07 * (1.0 + 0.5 * z) * (1.0 - 0.6 * smooth(u, 0.8, 1.0));
        let bright = ctx.color(0.25);
        let dart = [(0.0, y + 0.8 * k, z), (k, y - 0.6 * k, z), (0.0, y - 0.1 * k, z), (-k, y - 0.6 * k, z), (0.0, y + 0.8 * k, z)];
        view.trace(strokes, &dart, bright);
        let trail: Vec<Place> = (0..=8).map(|i| spot(u - 0.05 * i as f32)).map(|(x, y, z)| (x, y - 0.1 * k, z)).collect();
        view.trace(strokes, &trail, bright.scaled(0.7));
    }
}

/// The sphere breaks into arcs and fragments, and rings run outwards on the
/// beat. `t` is the time since then, in steps. Everything fades; nothing
/// flashes.
fn bang(strokes: &mut Vec<Stroke>, t: f32, round: u32, ctx: &EffectCtx) {
    let rush = |u: f32| 1.0 - (1.0 - u.clamp(0.0, 1.0)).powi(2);
    // The outline of the sphere in five pieces.
    if t < 1.6 {
        let u = t / 1.6;
        for i in 0..5 {
            let mid = (i as f32 + 0.5) / 5.0;
            let (s, c) = (mid * TAU).sin_cos();
            let away = 0.45 * rush(u);
            let arc: Vec<P> = ring(0.5 * (1.0 - 0.3 * u), 1.0, 0.8 * u, mid - 0.075, mid + 0.075).iter().map(|p| (p.0 + c * away, p.1 + s * away)).collect();
            draw(strokes, &arc, ctx.color(0.5).scaled(1.0 - u));
        }
    }
    for (i, (slim, turn)) in [(0.3, 0.5), (1.0, 0.0), (0.4, -0.7)].into_iter().enumerate() {
        let u = (t - i as f32) / 1.7;
        if (0.0..1.0).contains(&u) {
            draw(strokes, &ring(0.1 + 0.95 * rush(u), slim, turn, 0.0, 1.0), ctx.color(0.45 + 0.12 * i as f32).scaled((1.0 - u).powf(1.6)));
        }
    }
    let count = 4 + (ctx.params.complexity() * 6.0) as u32;
    let u = t / 3.4;
    if u < 1.0 {
        for i in 0..count {
            let part = |n: u32| (hash(i + 64 * round, n, 0xba6) & 0xffff) as f32 / 65_535.0;
            let (s, c) = ((i as f32 + 0.7 * part(0)) / count as f32 * TAU).sin_cos();
            let away = 0.12 + (0.5 + 0.9 * part(1)) * rush(u);
            let spin = part(2) * TAU + (part(3) - 0.5) * 9.0 * u;
            let size = (0.05 + 0.05 * part(4)) * (1.0 + u);
            let corner = |k: f32, long: f32| (c * away + long * size * (spin + k * TAU).cos(), s * away + long * size * (spin + k * TAU).sin());
            let shard = [corner(0.0, 1.5), corner(0.35, 0.8), corner(0.6, 1.0), corner(0.0, 1.5)];
            draw(strokes, &shard, ctx.color(0.3 * part(5)).scaled(1.0 - u));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AudioFeatures;
    use crate::effects::{Look, Params};
    use crate::font::TextLayouts;
    use crate::scan::{ScanConfig, Scanner};
    use crate::svg::Artwork;

    /// Plays `beats` beats at 120 BPM and shows every picture to `look_at`.
    fn play(effect: &mut TrenchRun, params: &Params, beats: u64, mut look_at: impl FnMut(f32, &[Stroke])) {
        let (text, art) = (TextLayouts::default(), Artwork::default());
        for tick in 0..beats * 30 {
            let phase = (tick % 30) as f32 / 30.0;
            let audio = AudioFeatures { beat_count: tick / 30, beat_phase: phase, bar_beat: (tick / 30 % 4) as u32, bpm: 120.0, ..AudioFeatures::busy() };
            let ctx = EffectCtx {
                time: tick as f32 / 60.0,
                audio: &audio,
                params,
                beat_pulse: (1.0 - phase).powi(3),
                bar_pulse: 0.0,
                hue_shift: 0.0,
                text: &text,
                art: &art,
                look: Look::Colorful,
            };
            let strokes = effect.render(&ctx);
            look_at(effect.clock.step + effect.clock.rate * phase, &strokes);
        }
    }

    fn knobs(speed: f32, complexity: f32, bars: f32) -> Params {
        let mut params = Params::default();
        params.0[1] = speed;
        params.0[3] = complexity;
        params.0[7] = bars;
        params
    }

    /// How many points each picture needs, for every two steps of the script:
    /// up to 500 the laser draws it 60 times per second, up to 1000 30 times.
    /// See the numbers with `--nocapture`.
    #[test]
    fn every_scene_is_drawn_often_enough() {
        for (complexity, limit) in [(0.1, 1000), (0.4, 1000), (0.6, 1000), (0.9, 1500)] {
            // As wide apart as still makes clean lines, to see the least it takes.
            let wide = ScanConfig::default().max_lit_step;
            let mut scanner = Scanner::new(ScanConfig { min_lit_step: wide, ..Default::default() });
            let mut most = [0; 16];
            let (mut smooth, mut all) = (0, 0);
            play(&mut TrenchRun::default(), &knobs(0.35, complexity, 1.0), 64, |step, strokes| {
                assert!(strokes.iter().flat_map(|s| &s.points).all(|p| p.0.abs() <= 1.0 && p.1.abs() <= 1.0), "step {step}: outside the picture");
                assert!(!strokes.is_empty(), "step {step}: nothing to see");
                let points = scanner.scan(strokes).len();
                let scene = &mut most[(step / 2.0) as usize % 16];
                *scene = points.max(*scene);
                all += 1;
                smooth += u32::from(points <= 500);
            });
            println!("complexity {complexity}: {most:?} points at most, 60 Hz in {} % of all pictures", smooth * 100 / all);
            assert!(most.iter().all(|&points| points <= limit), "complexity {complexity}: {most:?}");
        }
    }

    #[test]
    fn shot_and_bang_fall_on_a_bar_at_every_speed() {
        for (speed, beats) in [(0.0, 64), (0.35, 32), (1.0, 16)] {
            let mut starts = Vec::new();
            let (mut tick, mut last) = (0u64, 0.0);
            play(&mut TrenchRun::default(), &knobs(speed, 0.4, 0.0), 200, |step, _| {
                if last < SHOT && step >= SHOT && tick > 0 {
                    starts.push(tick);
                }
                last = step;
                tick += 1;
            });
            assert!(starts.iter().all(|tick| tick % 120 == 0), "on a bar's first beat: {starts:?}");
            assert!(starts.windows(2).all(|w| w[1] - w[0] == beats * 30), "every {beats} beats: {starts:?}");
        }
    }

    #[test]
    fn the_script_ends_when_the_auto_mode_moves_on() {
        // Changes every 2, 4, 8 and 16 bars, one step per beat.
        for (knob, start) in [(0.0, 24.0), (0.4, 16.0), (0.6, 0.0), (1.0, 0.0)] {
            let mut first = None;
            play(&mut TrenchRun::default(), &knobs(0.35, 0.4, knob), 1, |step, _| _ = first.get_or_insert(step));
            assert_eq!(first, Some(start));
        }
    }

    #[test]
    fn a_dimmed_picture_has_the_same_lines() {
        let count = |brightness: f32| {
            let mut params = knobs(0.35, 0.4, 1.0);
            params.0[6] = brightness;
            let mut lines = Vec::new();
            play(&mut TrenchRun::default(), &params, 32, |_, strokes| lines.push(strokes.len()));
            lines
        };
        assert_eq!(count(0.8), count(0.05));
    }

    #[test]
    fn curves_go_through_their_keys_and_not_beyond() {
        let k = [(0.0, 1.0), (2.0, 5.0), (3.0, 5.0), (7.0, -1.0)];
        for (t, v) in k {
            assert!((keys(t, &k) - v).abs() < 1e-5);
        }
        assert!((0..100).all(|i| (-1.0..=5.0).contains(&keys(i as f32 * 0.1 - 1.0, &k))));
    }

    #[test]
    fn every_round_has_every_obstacle_once() {
        for round in 0..50 {
            for (a, b) in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)] {
                assert_ne!(Obstacle::at(a, round), Obstacle::at(b, round));
            }
        }
    }

    #[test]
    fn the_far_side_of_the_sphere_is_hidden() {
        let view = View { radius: RADIUS, height: 10.0, side: 0.0, beside: (0.0, 1.0), pitch: (-1.0, 0.0), roll: (0.0, 1.0), focal: 1.0 };
        assert!(view.see((0.0, 0.0, 0.0)).1 > 0.0, "right below us");
        assert!(view.see((0.0, 0.0, 12.0 * RIB)).1 < 0.0, "the opposite side");
        let mut strokes = Vec::new();
        view.trace(&mut strokes, &way((0.0, 0.0, 0.0), (0.0, 0.0, 12.0 * RIB), 24), Rgb::new(1.0, 1.0, 1.0));
        let end = strokes[0].points.last().unwrap().1;
        assert!((end - view.size()).abs() < 0.02, "the line ends at the outline: {end} and {}", view.size());
    }
}
