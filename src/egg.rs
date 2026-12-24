//! A fried egg that spins in 3D like a tilted plate. Now and then it is tossed
//! as if from a pan: up, a turn, and it lands with a wobble.
//!
//! The egg lies in a space of its own: x and y along the egg white, z up
//! through the yolk, 1 is about the egg white's radius. `Pose` turns that into
//! a place in the picture. Everything that moves adds up small steps in time
//! (`FriedEgg`), so nothing jumps when the clock or a knob does.

use std::f32::consts::{PI, TAU};

use crate::effects::{Effect, EffectCtx, Look, Params};
use crate::laser::{Rgb, Stroke};
use crate::matrix::{hash, tick};

/// Yellow, on the scale of `Rgb::from_hue`.
const YOLK: f32 = 0.135;
/// How far we are from the egg: smaller means more perspective.
const EYE: f32 = 4.0;
/// A toss takes so many beats.
const TOSS_BEATS: f32 = 2.0;
/// The pan's rim, and how far it stands above the egg white.
const RIM: f32 = 1.28;
const RIM_UP: f32 = 0.14;
/// The direction of its handle.
const HANDLE: f32 = -0.6;

type P = (f32, f32);

/// 0 up to `from`, 1 after `to`, and a smooth way between them.
fn smooth(x: f32, from: f32, to: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Moves `value` towards `target`, the faster the higher `rate` is.
fn follow(value: &mut f32, target: f32, rate: f32, dt: f32) {
    if target.is_finite() {
        *value += (target - *value) * (1.0 - (-rate * dt).exp());
    }
}

/// How something lies in the picture.
struct Pose {
    /// Its middle, and its size.
    at: P,
    size: f32,
    /// 0: we look straight down on the yolk. A quarter turn: from the side.
    tilt: f32,
    /// How far the edges lag behind while it turns over.
    lag: f32,
    /// To the left or right.
    yaw: f32,
}

impl Pose {
    fn place(&self, (x, y, z): (f32, f32, f32)) -> P {
        let (ts, tc) = (self.tilt + self.lag * y.abs()).sin_cos();
        let (y, z) = (y * tc + z * ts, z * tc - y * ts);
        let (ys, yc) = self.yaw.sin_cos();
        let (x, z) = (x * yc + z * ys, z * yc - x * ys);
        let k = self.size * EYE / (EYE - z);
        (self.at.0 + k * x, self.at.1 + k * y)
    }
}

/// How far the egg white reaches in direction `a`: runny, but no flower.
fn edge(a: f32) -> f32 {
    0.88 + 0.085 * (2.0 * a + 0.6).sin() + 0.075 * (3.0 * a + 2.1).sin() + 0.04 * (5.0 * a + 4.0).sin() + 0.02 * (7.0 * a + 1.0).sin()
}

/// Twice the area inside a closed line; below 0 if it runs clockwise.
fn area(shape: &[P]) -> f32 {
    let next = shape.iter().cycle().skip(1);
    shape.iter().zip(next).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum()
}

/// Whether a closed line runs around `p`.
fn inside(p: P, shape: &[P]) -> bool {
    let next = shape.iter().cycle().skip(1);
    shape.iter().zip(next).filter(|(a, b)| (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1)).count() % 2 == 1
}

/// The line around a cloud of points, counter-clockwise. For a dome that is
/// its outline from any side.
fn around(mut cloud: Vec<P>) -> Vec<P> {
    cloud.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let half = |points: &mut dyn Iterator<Item = &P>| {
        let mut line: Vec<P> = Vec::new();
        for &p in points {
            while let [.., a, b] = line[..] {
                if (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0) > 0.0 {
                    break;
                }
                line.pop();
            }
            line.push(p);
        }
        line.pop();
        line
    };
    let mut line = half(&mut cloud.iter());
    line.extend(half(&mut cloud.iter().rev()));
    line
}

/// The parts of a closed line that no shape in front of it covers.
fn uncovered(line: &[P], shapes: &[&[P]]) -> Vec<Vec<P>> {
    let covered = |p: P| shapes.iter().any(|shape| inside(p, shape));
    let hidden: Vec<bool> = line.iter().map(|&p| covered(p)).collect();
    let n = line.len();
    // Start where the line is hidden, so that no part is cut in two.
    let Some(start) = hidden.iter().position(|&h| h) else {
        return vec![line.iter().chain(line.first()).copied().collect()];
    };
    let mut parts: Vec<Vec<P>> = Vec::new();
    for i in start..start + n {
        let (a, b) = (line[i % n], line[(i + 1) % n]);
        let (from, to) = (hidden[i % n], hidden[(i + 1) % n]);
        if from != to {
            // Where exactly it goes under or comes out again.
            let (mut u, mut v) = (0.0, 1.0);
            let at = |t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            for _ in 0..8 {
                let mid = (u + v) / 2.0;
                if covered(at(mid)) == from { u = mid } else { v = mid }
            }
            if from {
                parts.push(Vec::new());
            }
            if let Some(part) = parts.last_mut() {
                part.push(at(u));
            }
        }
        if !to && let Some(part) = parts.last_mut() {
            part.push(b);
        }
    }
    // Crumbs cost the laser a jump each and show nothing.
    parts.retain(|part| part.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).sum::<f32>() > 0.04);
    parts
}

/// A fried egg. It spins with the speed and rotation knobs, the yolk hops on
/// the kick and the egg white trembles with the bass. The speed knob picks
/// whether it is tossed every 8, 4 or 2 bars. From half complexity it lies in
/// a pan, from three quarters fat splashes around it.
#[derive(Default)]
pub struct FriedEgg {
    last_time: f32,
    beat: u64,
    /// Bars since the last toss.
    bars: u32,
    started: bool,
    /// How far a toss has got, 0 to 1.
    toss: Option<f32>,
    /// Seconds since the last landing.
    landed: f32,
    /// The egg's turn around its yolk.
    spin: f32,
    /// Where it is in its slow sway, and the egg white in its trembling.
    sway: f32,
    tremble: f32,
    /// Counts the splashes of fat.
    splash: f32,
    /// Smoothed: the kick, the bass, the swing before a toss, and how much
    /// of the pan is there.
    kick: f32,
    bass: f32,
    swing: f32,
    pan: f32,
}

impl FriedEgg {
    fn advance(&mut self, ctx: &EffectCtx) {
        let dt = Some(tick(&mut self.last_time, ctx.time)).filter(|dt| dt.is_finite()).unwrap_or(0.0);
        let speed = ctx.params.speed();
        let wait = if speed < 0.45 { 8 } else if speed < 1.45 { 4 } else { 2 };

        if !self.started {
            self.started = true;
            self.beat = ctx.audio.beat_count;
            self.landed = 9.0;
            self.pan = f32::from(ctx.params.complexity() >= 0.5);
            // The first toss comes with the next bar, so that the auto mode
            // always gets to see one.
            self.bars = wait - 1;
        }
        let last_beat = ctx.audio.bar_beat == 3;
        if self.beat != ctx.audio.beat_count {
            self.beat = ctx.audio.beat_count;
            if ctx.audio.bar_beat == 0 {
                self.bars += 1;
                if self.bars >= wait && self.toss.is_none() {
                    self.bars = 0;
                    self.toss = Some(0.0);
                }
            }
        }
        self.landed = (self.landed + dt).min(9.0);
        if let Some(toss) = &mut self.toss {
            // Once in the air, it no longer cares about the music.
            let bpm = if ctx.audio.bpm >= 60.0 { ctx.audio.bpm.min(200.0) } else { 120.0 };
            *toss += dt * bpm / 60.0 / TOSS_BEATS;
            if *toss >= 1.0 {
                self.toss = None;
                self.landed = 0.0;
            }
        }

        let knob = ctx.params.rotation();
        self.spin += dt * 3.6 * knob / (0.3 + knob.abs()) * speed.sqrt() * (1.0 + 1.2 * self.kick);
        self.spin = self.spin.rem_euclid(TAU);
        self.sway = (self.sway + dt * 1.3 * speed.sqrt()).rem_euclid(TAU);
        self.tremble = (self.tremble + dt * 11.0).rem_euclid(2.0 * TAU);
        self.splash = (self.splash + dt * 1.6).rem_euclid(1024.0);
        follow(&mut self.kick, ctx.kick(), 30.0, dt);
        follow(&mut self.bass, ctx.audio.bass.clamp(0.0, 1.0), 12.0, dt);
        let ready = self.toss.is_none() && last_beat && self.bars + 1 >= wait;
        follow(&mut self.swing, f32::from(ready), if ready { 7.0 } else { 14.0 }, dt);
        follow(&mut self.pan, f32::from(ctx.params.complexity() >= 0.5), 5.0, dt);
    }

    /// The wobble after a landing, -1 to 1.
    fn wobble(&self) -> f32 {
        (-3.2 * self.landed).exp() * (13.0 * self.landed).sin()
    }

    /// The egg while it lies still. `pan` 1 leaves room for the pan's handle;
    /// the pan itself always lies like that.
    fn rest(&self, pan: f32) -> Pose {
        let room = 1.0 - 0.21 * pan;
        Pose {
            at: (-0.17 * pan * room, (-0.04 - 0.11 * self.swing) * room),
            size: (0.86 - 0.27 * pan) * room,
            tilt: 0.85 + 0.2 * self.sway.sin() + 0.12 * self.swing,
            lag: 0.0,
            yaw: 0.32 * self.sway.cos(),
        }
    }

    fn egg(&self) -> Pose {
        let rest = self.rest(self.pan);
        let wobble = self.wobble();
        let toss = self.toss.unwrap_or(0.0);
        let high = 4.0 * toss * (1.0 - toss);
        Pose {
            at: (rest.at.0, rest.at.1 + (0.36 + 0.08 * self.pan) * high),
            // Tossed a little away from us.
            size: rest.size / (1.0 + 0.3 * high),
            // The far edge comes up first, and over towards us.
            tilt: rest.tilt - TAU * (0.6 * toss + 0.4 * smooth(toss, 0.0, 1.0)) + 0.22 * wobble,
            lag: 0.75 * (PI * toss).sin() - 0.3 * wobble,
            yaw: rest.yaw,
        }
    }
}

/// The colours of egg white, yolk and pan. The colour knob's default gives a
/// real egg; the auto mode's colour changes leave it alone.
fn colors(ctx: &EffectCtx) -> [Rgb; 3] {
    if ctx.look == Look::Matrix {
        return [ctx.code_color(0.65), ctx.code_color(0.1), ctx.code_color(0.0).scaled(0.5)];
    }
    let hue = |offset: f32| ctx.steady_color(offset - Params::default().hue());
    let (tint, white) = (hue(YOLK), ctx.params.brightness());
    let pale = |c: f32| 0.88 * white + 0.12 * c;
    [Rgb::new(pale(tint.r), pale(tint.g), pale(tint.b)), tint, hue(YOLK + 0.45).scaled(0.7)]
}

impl Effect for FriedEgg {
    fn name(&self) -> &'static str {
        "Spiegelei"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        self.advance(ctx);
        let (egg, wobble) = (self.egg(), self.wobble());
        let [white_color, yolk_color, pan_color] = colors(ctx);

        // The egg white. Its edge trembles like jelly and is a little wavy.
        let shake = 0.008 + 0.04 * self.bass + 0.06 * wobble.abs();
        // The line starts next to the pan's handle: a short way for the laser.
        let white: Vec<P> = (0..96)
            .map(|i| HANDLE + i as f32 / 96.0 * TAU - self.spin)
            .map(|a| {
                let r = edge(a) + shake * ((4.0 * a + 0.7).sin() * self.tremble.sin() + 0.7 * (6.0 * a + 2.0).sin() * (1.5 * self.tremble).sin());
                let up = 0.035 * (3.0 * a + 1.0).sin() + 1.2 * shake * (2.0 * a + self.tremble).sin();
                let (s, c) = (a + self.spin).sin_cos();
                egg.place((r * c, r * s, up))
            })
            .collect();

        // The yolk: rings of a dome, and the line around them.
        let (wide, tall) = (0.37 * (1.0 + 0.08 * self.kick + 0.1 * wobble), 0.38 * (1.0 + 0.45 * self.kick - 0.45 * wobble));
        let (s, c) = (self.spin + 0.8).sin_cos();
        let mut dome = Vec::with_capacity(7 * 40);
        for ring in 0..7 {
            let (up, out) = (ring as f32 / 7.0 * PI / 2.0).sin_cos();
            for i in 0..40 {
                let (y, x) = (i as f32 / 40.0 * TAU).sin_cos();
                dome.push(egg.place((0.14 * c + wide * out * x, 0.14 * s + wide * out * y, tall * up)));
            }
        }
        let yolk = around(dome);

        // From above the yolk covers the egg white, from below the other way
        // round: then the yolk only peeps out past the edge.
        let above = area(&white) > 0.0;
        let mut strokes = Vec::new();
        let mut show = |parts: Vec<Vec<P>>, color: Rgb| {
            // The size knob makes the whole picture smaller. At its largest it
            // just fits.
            let s = (ctx.params.size() + 0.17).min(1.0);
            for part in parts {
                strokes.push(Stroke::open(part.iter().map(|p| (p.0 * s, p.1 * s)).collect(), color));
            }
        };
        let (over_white, over_yolk): (&[&[P]], &[&[P]]) = if above { (&[&yolk], &[]) } else { (&[], &[&white]) };
        show(uncovered(&white, over_white), white_color);
        show(uncovered(&yolk, over_yolk), yolk_color);
        if above {
            show(vec![shine(&yolk)], white_color.scaled(smooth(area(&white) / area(&yolk), 1.0, 3.0)));
        }

        let rest = self.rest(1.0);
        if ctx.params.complexity() >= 0.75 && self.toss.is_none() {
            for i in 0..4 {
                let t = self.splash + i as f32 / 4.0;
                let (n, t) = (t as u32, t.fract());
                let part = |k: u32| (hash(n, i, k) & 0xffff) as f32 / 65_535.0;
                let (s, c) = (TAU * part(1)).sin_cos();
                let drop = |t: f32| {
                    let r = 0.95 + (0.2 + 0.4 * part(2)) * t;
                    rest.place((r * c, r * s, 0.1 + (1.2 + part(3)) * t * (1.0 - t)))
                };
                let dash = [drop(t), drop(t + 0.14)];
                let light = (PI * t).sin();
                if light > 0.15 && !dash.iter().any(|&p| inside(p, &white) || inside(p, &yolk)) {
                    show(vec![dash.to_vec()], yolk_color.scaled(light));
                }
            }
        }
        if self.pan > 0.05 {
            show(uncovered(&pan(&rest), &[&white, &yolk]), pan_color.scaled(self.pan));
        }
        strokes
    }
}

/// The light on the yolk: a bow inside its outline, always at the upper left.
fn shine(yolk: &[P]) -> Vec<P> {
    let n = yolk.len() as f32;
    let mid = yolk.iter().fold((0.0, 0.0), |m, p| (m.0 + p.0 / n, m.1 + p.1 / n));
    let reach = |a: f32| {
        // How far the outline is from its middle in this direction.
        let (s, c) = a.sin_cos();
        let next = yolk.iter().cycle().skip(1);
        yolk.iter()
            .zip(next)
            .filter_map(|(p, q)| {
                let (px, py, dx, dy) = (p.0 - mid.0, p.1 - mid.1, q.0 - p.0, q.1 - p.1);
                let cross = c * dy - s * dx;
                let along = (c * py - s * px) / -cross;
                (0.0..=1.0).contains(&along).then_some((px + along * dx) * c + (py + along * dy) * s)
            })
            .fold(0.0, f32::max)
    };
    (0..=10)
        .map(|i| (0.3 + 0.24 * i as f32 / 10.0) * TAU)
        .map(|a| (mid.0 + 0.66 * reach(a) * a.cos(), mid.1 + 0.66 * reach(a) * a.sin()))
        .collect()
}

/// The pan's rim and its handle, in one line.
fn pan(pose: &Pose) -> Vec<P> {
    let mut line: Vec<P> = (0..=80)
        .map(|i| HANDLE + 0.1 + (TAU - 0.2) * i as f32 / 80.0)
        .map(|a| pose.place((RIM * a.cos(), RIM * a.sin(), RIM_UP)))
        .collect();
    let (s, c) = HANDLE.sin_cos();
    for (along, across) in [(1.98, -0.09), (2.03, 0.0), (1.98, 0.09)] {
        line.push(pose.place((along * c - across * s, along * s + across * c, RIM_UP + 0.25 * (along - RIM))));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AudioFeatures;
    use crate::font::TextLayouts;
    use crate::scan::{ScanConfig, Scanner};
    use crate::svg::Artwork;

    /// One picture, `tick` sixtieths of a second into music at 120 BPM.
    fn picture(egg: &mut FriedEgg, tick: u64, time: f32, knobs: Params, look: Look) -> Vec<Stroke> {
        let (text, art) = (TextLayouts::default(), Artwork::default());
        let phase = (tick % 30) as f32 / 30.0;
        let audio = AudioFeatures { beat_count: tick / 30, beat_phase: phase, bar_beat: (tick / 30 % 4) as u32, bpm: 120.0, ..AudioFeatures::busy() };
        egg.render(&EffectCtx {
            time,
            audio: &audio,
            params: &knobs,
            beat_pulse: (1.0 - phase).powi(3),
            bar_pulse: 0.0,
            hue_shift: 0.3,
            text: &text,
            art: &art,
            look,
        })
    }

    fn knobs(size: f32, speed: f32, complexity: f32) -> Params {
        let mut params = Params::default();
        params.0[4] = 1.0;
        (params.0[0], params.0[1], params.0[3]) = (size, speed, complexity);
        params
    }

    #[test]
    fn it_is_drawn_60_times_per_second_and_stays_in_the_picture() {
        for (size, speed) in [(0.6, 0.35), (1.0, 0.35), (1.0, 1.0)] {
            for complexity in [0.1, 0.4, 0.6, 0.9] {
                // The scanner takes more than 500 points as soon as they would
                // lie too far apart for clean lines.
                let mut scanner = Scanner::new(ScanConfig::default());
                let mut egg = FriedEgg::default();
                // The first picture is without a pan, so that it fades in.
                picture(&mut egg, 0, 0.0, knobs(size, speed, 0.0), Look::Colorful);
                let (mut slow, mut lines, mut reach) = (0, 0, 0.0f32);
                for tick in 0..1200 {
                    let strokes = picture(&mut egg, tick, tick as f32 / 60.0, knobs(size, speed, complexity), Look::Colorful);
                    assert!(!strokes.is_empty());
                    slow += u32::from(scanner.scan(&strokes).len() > 500);
                    lines = lines.max(strokes.len());
                    reach = strokes.iter().flat_map(|s| &s.points).fold(reach, |r, p| r.max(p.0.abs()).max(p.1.abs()));
                }
                println!("size {size}, speed {speed}, complexity {complexity}: {slow} pictures too slow, {lines} lines at most, reaches to {reach:.2}");
                assert!(slow == 0 && reach <= 1.0);
            }
        }
    }

    #[test]
    fn it_is_tossed_on_a_bar_and_lands_on_a_beat() {
        // The speed knob and the bars between two tosses.
        for (speed, bars) in [(0.0, 8), (0.35, 4), (1.0, 2)] {
            let mut egg = FriedEgg::default();
            let (mut starts, mut flying) = (Vec::new(), false);
            for tick in 0..120 * 20 {
                picture(&mut egg, tick, tick as f32 / 60.0, knobs(0.6, speed, 0.4), Look::Colorful);
                if egg.toss.is_some() != flying {
                    flying = !flying;
                    if flying {
                        starts.push(tick);
                    } else {
                        let late = tick - starts.last().unwrap();
                        assert!(late.abs_diff(60) <= 1, "lands two beats later, not after {late}");
                    }
                }
            }
            assert_eq!(starts[0], 120, "the first one comes with the next bar");
            assert!(starts.windows(2).all(|w| w[1] - w[0] == bars * 120), "every {bars} bars: {starts:?}");
        }
    }

    #[test]
    fn it_never_jumps() {
        let mut egg = FriedEgg::default();
        let mut before: Option<[P; 4]> = None;
        for tick in 0..2400u64 {
            // The clock jumps ahead, back, and is no number; the beats jump;
            // all knobs jump.
            let time = match tick {
                700 => f32::NAN,
                0..700 => tick as f32 / 60.0,
                701..1400 => 500.0 + tick as f32 / 60.0,
                _ => tick as f32 / 60.0,
            };
            let beats = if tick < 1700 { tick } else { tick + 30 * 1001 };
            let knob = (tick / 170 % 3) as f32 / 2.0;
            let mut params = Params([knob; 8]);
            params.0[0] = 0.6;
            picture(&mut egg, beats, time, params, Look::Colorful);
            let (pose, (s, c)) = (egg.egg(), egg.spin.sin_cos());
            let now = [(c, s, 0.0), (-s, c, 0.0), (-c, -s, 0.0), (0.0, 0.0, 0.3)].map(|p| pose.place(p));
            if let Some(before) = before {
                for (a, b) in before.iter().zip(&now) {
                    let way = (a.0 - b.0).hypot(a.1 - b.1);
                    assert!(way < 0.25, "picture {tick}: a jump of {way}");
                }
            }
            before = Some(now);
        }
    }

    #[test]
    fn from_below_there_is_no_yolk() {
        let mut egg = FriedEgg::default();
        let mut hidden = 0;
        for tick in 0..240 {
            let strokes = picture(&mut egg, tick, tick as f32 / 60.0, knobs(0.6, 0.35, 0.4), Look::Colorful);
            let yolk = strokes.iter().filter(|s| s.color.r > 0.5 && s.color.b < 0.1).count();
            if yolk == 0 {
                assert!(egg.toss.is_some(), "only a tossed egg shows its underside");
                hidden += 1;
            }
        }
        assert!((6..40).contains(&hidden), "a short moment, not {hidden} pictures");
    }

    #[test]
    fn the_colours_are_an_egg_or_all_green() {
        let default = picture(&mut FriedEgg::default(), 0, 0.0, Params::default(), Look::Colorful);
        let yellowest = |strokes: &[Stroke]| strokes.iter().map(|s| s.color).min_by(|a, b| a.b.total_cmp(&b.b)).unwrap();
        let (white, yolk) = (default[0].color, yellowest(&default));
        assert!(white.r.min(white.g).min(white.b) > 0.85 * white.r, "white: {white:?}");
        assert!(yolk.r > 0.7 && yolk.g > 0.6 && yolk.b < 0.1, "yellow: {yolk:?}");
        let mut turned = Params::default();
        turned.0[2] = 0.8;
        assert_ne!(yellowest(&picture(&mut FriedEgg::default(), 0, 0.0, turned, Look::Colorful)), yolk, "the knob counts");
        for stroke in picture(&mut FriedEgg::default(), 0, 0.0, knobs(0.6, 0.35, 0.9), Look::Matrix) {
            assert!(stroke.color.g > stroke.color.r && stroke.color.g > stroke.color.b, "green: {:?}", stroke.color);
        }
    }

    #[test]
    fn what_is_covered_is_cut_away() {
        let square = |x: f32, r: f32| [(x - r, -r), (x + r, -r), (x + r, r), (x - r, r)];
        let line: Vec<P> = (0..40).map(|i| (i as f32 / 40.0 * TAU).sin_cos()).map(|(y, x)| (0.5 * x, 0.5 * y)).collect();
        assert_eq!(uncovered(&line, &[]), [[&line[..], &line[..1]].concat()], "all of it, closed");
        let parts = uncovered(&line, &[&square(0.5, 0.2)]);
        assert_eq!(parts.len(), 1);
        assert!((parts[0][0].1 - 0.2).abs() < 0.01 && (parts[0].last().unwrap().1 + 0.2).abs() < 0.01, "{parts:?}");
        assert!(uncovered(&line, &[&square(0.0, 0.9)]).is_empty());
    }

    #[test]
    fn a_line_around_points_leaves_none_outside() {
        let line = around(vec![(0.0, 0.0), (1.0, 0.0), (0.5, 0.4), (1.0, 1.0), (0.0, 1.0), (0.5, 0.0)]);
        assert_eq!(line, [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]);
    }
}
