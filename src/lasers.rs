//! Several lasers side by side: where each one stands, how it is calibrated,
//! and how they share one picture.
//!
//! Everything here changes strokes, before the scanner and before the safety
//! stage of the laser they are for. It knows nothing about zones: moving or
//! turning a picture never moves the zone, it only moves the picture inside
//! it, and whatever ends up outside stays dark.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::laser::{Rgb, Stroke};

pub const MAX_LASERS: usize = 8;

/// How far the test picture's frame and each piece of a wide picture reach
/// from the middle. When the frames of two neighbours touch on the wall,
/// their pieces of a wide picture join up.
pub const PICTURE_EDGE: f32 = 0.88;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    #[default]
    Large,
    /// Less power: the simulator draws it dimmer.
    Small,
}

impl Size {
    /// How bright simulator and preview draw it. Drawing only: this never
    /// changes what a laser gets.
    pub fn drawn_power(self) -> f32 {
        match self {
            Size::Large => 1.0,
            Size::Small => 0.6,
        }
    }
}

/// Lines one laser's picture up with the others. All of it is applied to the
/// picture, never to the zone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    /// Half a picture is 1.
    pub shift_x: f32,
    pub shift_y: f32,
    pub size: f32,
    /// Width on top of `size`: a laser that hits the wall at an angle draws
    /// too wide.
    pub width: f32,
    /// Straightens a picture that is taller on one side (`lean_x`) or wider
    /// at the top or bottom (`lean_y`), because the laser stands off to the
    /// side.
    pub lean_x: f32,
    pub lean_y: f32,
    /// Degrees, counter-clockwise.
    pub turn: f32,
    /// Swaps left and right, for example for projection from behind.
    pub mirror: bool,
    /// Can only dim: 1 is the full brightness of the picture.
    pub brightness: f32,
}

impl Default for Calibration {
    fn default() -> Self {
        Self { shift_x: 0.0, shift_y: 0.0, size: 1.0, width: 1.0, lean_x: 0.0, lean_y: 0.0, turn: 0.0, mirror: false, brightness: 1.0 }
    }
}

/// `value` within the limits; `standard` if it is no number.
fn within(value: f32, min: f32, max: f32, standard: f32) -> f32 {
    if value.is_nan() { standard } else { value.clamp(min, max) }
}

impl Calibration {
    /// Every value within its limits, whatever was put in.
    pub fn sound(&self) -> Self {
        Self {
            shift_x: within(self.shift_x, -1.0, 1.0, 0.0),
            shift_y: within(self.shift_y, -1.0, 1.0, 0.0),
            size: within(self.size, 0.2, 1.5, 1.0),
            width: within(self.width, 0.5, 1.5, 1.0),
            lean_x: within(self.lean_x, -0.4, 0.4, 0.0),
            lean_y: within(self.lean_y, -0.4, 0.4, 0.0),
            turn: within(self.turn, -180.0, 180.0, 0.0),
            mirror: self.mirror,
            brightness: within(self.brightness, 0.0, 1.0, 1.0),
        }
    }

    /// Mirrors, straightens, scales, turns and shifts the picture, in this
    /// order.
    pub fn apply<'a>(&self, strokes: Cow<'a, [Stroke]>) -> Cow<'a, [Stroke]> {
        if *self == Self::default() {
            return strokes;
        }
        let me = self.sound();
        let (sin, cos) = me.turn.to_radians().sin_cos();
        let flip = if me.mirror { -me.size } else { me.size };
        map(&strokes, me.brightness, |(x, y)| {
            // Seen in perspective. Within the picture this is at least 0.2.
            let far = (1.0 + me.lean_x * x + me.lean_y * y).max(0.1);
            let (x, y) = (x / far * flip * me.width, y / far * me.size);
            (x * cos - y * sin + me.shift_x, x * sin + y * cos + me.shift_y)
        })
    }
}

fn map(strokes: &[Stroke], light: f32, to: impl Fn((f32, f32)) -> (f32, f32)) -> Cow<'static, [Stroke]> {
    strokes.iter().map(|s| Stroke { points: s.points.iter().map(|&p| to(p)).collect(), color: s.color.scaled(light), closed: s.closed }).collect()
}

/// The same lines without light: the laser follows them in the dark.
pub fn darkened(strokes: &[Stroke]) -> Cow<'static, [Stroke]> {
    strokes.iter().map(|s| Stroke { color: Rgb::BLACK, ..s.clone() }).collect()
}

/// One laser as the user sets it up.
#[derive(Clone, Debug, PartialEq)]
pub struct LaserSetup {
    pub name: String,
    pub size: Size,
    pub on: bool,
    /// Where its picture is, left (-) to right (+), counted in picture
    /// widths: neighbours 1 apart touch without a gap.
    pub place: f32,
    pub calibration: Calibration,
}

impl LaserSetup {
    pub const FARTHEST: f32 = 5.0;
    const LONGEST_NAME: usize = 24;

    pub fn new(name: &str, size: Size, place: f32) -> Self {
        Self { name: name.into(), size, on: true, place, calibration: Calibration::default() }
    }

    pub fn make_sound(&mut self) {
        self.place = within(self.place, -Self::FARTHEST, Self::FARTHEST, 0.0);
        self.calibration = self.calibration.sound();
    }

    /// One line for the settings file.
    pub fn to_line(&self) -> String {
        let c = &self.calibration;
        let name: String = self.name.chars().filter(|c| !c.is_control()).take(Self::LONGEST_NAME).collect();
        format!(
            "size={} on={} place={} shift_x={} shift_y={} scale={} width={} lean_x={} lean_y={} turn={} mirror={} brightness={} name={name}",
            if self.size == Size::Small { "small" } else { "large" },
            self.on,
            self.place,
            c.shift_x,
            c.shift_y,
            c.size,
            c.width,
            c.lean_x,
            c.lean_y,
            c.turn,
            c.mirror,
            c.brightness,
        )
    }

    /// Reads what `to_line` wrote. Whatever is missing or makes no sense
    /// gets its default.
    pub fn from_line(line: &str) -> Self {
        let (values, name) = line.split_once("name=").unwrap_or((line, ""));
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(Self::LONGEST_NAME).collect();
        let mut me = Self::new(if name.is_empty() { "Laser" } else { &name }, Size::Large, 0.0);
        let c = &mut me.calibration;
        for (key, value) in values.split_whitespace().filter_map(|v| v.split_once('=')) {
            let number = value.parse().unwrap_or(f32::NAN);
            match key {
                "size" if value == "small" => me.size = Size::Small,
                "on" => me.on = value != "false",
                "place" => me.place = number,
                "shift_x" => c.shift_x = number,
                "shift_y" => c.shift_y = number,
                "scale" => c.size = number,
                "width" => c.width = number,
                "lean_x" => c.lean_x = number,
                "lean_y" => c.lean_y = number,
                "turn" => c.turn = number,
                "mirror" => c.mirror = value == "true",
                "brightness" => c.brightness = number,
                _ => {}
            }
        }
        me.make_sound();
        me
    }
}

/// How the lasers play together.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    /// Every laser shows the same picture.
    #[default]
    Same,
    /// The right half shows it the other way round.
    Mirror,
    /// The picture runs from left to right, each laser a little later.
    Wave,
    /// One laser per beat, from left to right.
    Turns,
    /// One picture across all of them; each shows the piece in its place.
    Wide,
    /// Each laser draws another part of the picture's lines.
    Share,
}

impl Mode {
    pub const ALL: [Mode; 6] = [Mode::Same, Mode::Mirror, Mode::Wave, Mode::Turns, Mode::Wide, Mode::Share];

    /// The name in the app.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Same => "Alle gleich",
            Mode::Mirror => "Gespiegelt",
            Mode::Wave => "Welle",
            Mode::Turns => "Abwechselnd",
            Mode::Wide => "Breitbild",
            Mode::Share => "Aufgeteilt",
        }
    }

    /// By its name in the app, or the beginning of it.
    pub fn find(name: &str) -> Option<Self> {
        let name = name.trim().to_lowercase();
        Self::ALL.into_iter().find(|m| !name.is_empty() && m.name().to_lowercase().starts_with(&name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orchestra {
    pub mode: Mode,
    /// All lasers aim at the same surface, so their pictures lie on top of
    /// each other. Otherwise they are side by side.
    pub overlay: bool,
    /// Auto mode also changes how the lasers play together.
    pub auto: bool,
    /// Wave: beats from one laser to the next.
    pub wave_beats: f32,
    /// Wide: 0 stretches the picture, 1 enlarges it evenly (top and bottom
    /// are then cut off).
    pub wide_height: f32,
}

impl Default for Orchestra {
    fn default() -> Self {
        Self { mode: Mode::Same, overlay: false, auto: true, wave_beats: 0.5, wide_height: 0.2 }
    }
}

impl Orchestra {
    pub fn sound(&self) -> Self {
        let standard = Self::default();
        Self {
            wave_beats: within(self.wave_beats, 0.0, 1.0, standard.wave_beats),
            wide_height: within(self.wide_height, 0.0, 1.0, standard.wide_height),
            ..*self
        }
    }

    pub fn to_line(&self) -> String {
        format!("mode={} overlay={} auto={} wave={} height={}", self.mode.name().replace(' ', "_"), self.overlay, self.auto, self.wave_beats, self.wide_height)
    }

    pub fn from_line(line: &str) -> Self {
        let mut me = Self::default();
        for (key, value) in line.split_whitespace().filter_map(|v| v.split_once('=')) {
            let number = value.parse().unwrap_or(f32::NAN);
            match key {
                "mode" => me.mode = Mode::find(&value.replace('_', " ")).unwrap_or_default(),
                "overlay" => me.overlay = value == "true",
                "auto" => me.auto = value != "false",
                "wave" => me.wave_beats = number,
                "height" => me.wide_height = number,
                _ => {}
            }
        }
        me.sound()
    }

    /// What the auto mode may change to. Never the same lines from every laser
    /// onto one surface: there their light would add up.
    pub fn next_modes(&self) -> Vec<Mode> {
        Mode::ALL.into_iter().filter(|&m| m != self.mode && !(self.overlay && m == Mode::Same)).collect()
    }

    /// Seconds from one laser to the next in a wave across `count` lasers.
    fn wave_step(&self, bpm: f32, count: usize) -> f32 {
        let beat = if bpm.is_finite() && bpm > 30.0 { 60.0 / bpm } else { 0.5 };
        (beat * self.wave_beats).min(Echo::LONGEST / count.saturating_sub(1).max(1) as f32)
    }
}

/// The lasers that are switched on, as they stand from left to right.
pub struct Lineup {
    /// Indices into the list of lasers.
    order: Vec<usize>,
    left: f32,
    width: f32,
}

/// What one laser does in this moment.
pub struct Part<'a> {
    pub strokes: Cow<'a, [Stroke]>,
    /// It is another laser's turn.
    pub waits: bool,
}

/// What the orchestra has to know about the music and the clock.
#[derive(Clone, Copy)]
pub struct Moment {
    pub time: f32,
    pub bpm: f32,
    pub beat_count: u64,
}

impl Lineup {
    pub fn of<'a>(setups: impl Iterator<Item = &'a LaserSetup>) -> Self {
        let mut lasers: Vec<(usize, f32)> = setups.enumerate().filter(|(_, s)| s.on).map(|(i, s)| (i, s.place)).collect();
        lasers.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let left = lasers.first().map_or(0.0, |l| l.1) - 0.5;
        let right = lasers.last().map_or(0.0, |l| l.1) + 0.5;
        Self { order: lasers.into_iter().map(|l| l.0).collect(), left, width: right - left }
    }

    /// The piece laser `idx`, standing at `place`, plays of the picture. A
    /// laser on its own always plays the plain picture.
    pub fn part<'a>(&self, orchestra: &Orchestra, idx: usize, place: f32, strokes: &'a [Stroke], echo: &'a Echo, now: Moment) -> Part<'a> {
        let count = self.order.len();
        let rank = self.order.iter().position(|&i| i == idx);
        let (Some(rank), true) = (rank, count > 1) else {
            return Part { strokes: strokes.into(), waits: false };
        };
        let mut waits = false;
        let strokes = match orchestra.mode {
            Mode::Same => strokes.into(),
            Mode::Mirror if place > self.left + self.width / 2.0 + 0.01 => map(strokes, 1.0, |(x, y)| (-x, y)),
            Mode::Mirror => strokes.into(),
            Mode::Wave => {
                let delay = rank as f32 * orchestra.wave_step(now.bpm, count);
                echo.at(now.time - delay).unwrap_or(strokes).into()
            }
            Mode::Turns => {
                waits = (now.beat_count % count as u64) as usize != rank;
                strokes.into()
            }
            Mode::Share => share(rank, count, strokes).into(),
            // On one surface there is no more room than for one picture.
            Mode::Wide if orchestra.overlay => strip(rank, count, strokes).into(),
            Mode::Wide => self.piece(place, orchestra.wide_height, strokes).into(),
        };
        Part { strokes, waits }
    }

    /// The piece of a picture stretched across the whole line-up that lies
    /// at `place`.
    fn piece(&self, place: f32, height: f32, strokes: &[Stroke]) -> Vec<Stroke> {
        let tall = 1.0 + height * (self.width - 1.0);
        let to = |&(x, y): &(f32, f32)| {
            let across = self.left + (x + 1.0) / 2.0 * self.width;
            ((across - place) * 2.0 * PICTURE_EDGE, y * tall * PICTURE_EDGE)
        };
        let e = PICTURE_EDGE;
        cut_out(strokes, to, [-e, -e, e, e])
    }
}

/// A line's points as one run, closed lines back to their start; None if one
/// of them is no number. Far beyond any picture it makes no difference how
/// far.
fn run_of(stroke: &Stroke, to: impl Fn(&(f32, f32)) -> (f32, f32)) -> Option<Vec<(f32, f32)>> {
    let mut run: Vec<_> = stroke.points.iter().map(to).map(|(x, y)| (x.clamp(-1e3, 1e3), y.clamp(-1e3, 1e3))).collect();
    if stroke.closed && run.len() > 1 {
        run.push(run[0]);
    }
    run.iter().all(|p| !p.0.is_nan() && !p.1.is_nan()).then_some(run)
}

/// Smallest part of a picture worth drawing. A last corner of it would only
/// be a bright spot, which the safety stage switches off anyway.
const SMALLEST_PART: f32 = 0.15;

/// Moves the strokes by `to` and keeps what lies in the window
/// (left, bottom, right, top).
fn cut_out(strokes: &[Stroke], to: impl Fn(&(f32, f32)) -> (f32, f32), window: [f32; 4]) -> Vec<Stroke> {
    let [x0, y0, x1, y1] = window;
    let mut piece = Vec::new();
    for s in strokes {
        let Some(run) = run_of(s, &to) else { continue };
        if run.iter().all(|p| p.0 >= x0 && p.0 <= x1 && p.1 >= y0 && p.1 <= y1) {
            piece.push(Stroke::open(run, s.color));
        } else {
            piece.extend(clip(&run, window).into_iter().map(|run| Stroke::open(run, s.color)));
        }
    }
    if extent(piece.iter().flat_map(|s| &s.points)) < SMALLEST_PART {
        piece.clear();
    }
    piece
}

/// The upright strip of the picture that laser `rank` of `count` draws when
/// all of them aim at one surface.
fn strip(rank: usize, count: usize, strokes: &[Stroke]) -> Vec<Stroke> {
    let at = |i: usize| i as f32 / count as f32 * 2.0 - 1.0;
    // The outer strips go on to the side, so nothing gets lost.
    let left = if rank == 0 { -4.0 } else { at(rank) };
    let right = if rank + 1 == count { 4.0 } else { at(rank + 1) };
    cut_out(strokes, |&p| p, [left, -4.0, right, 4.0])
}

/// The part of the lines that laser `rank` of `count` draws: all lines one
/// after the other, cut into parts of the same length. So every laser has
/// about the same work, and a single line is shared as well. A picture too
/// small to share is drawn by the first laser alone.
fn share(rank: usize, count: usize, strokes: &[Stroke]) -> Vec<Stroke> {
    let runs: Vec<(Vec<(f32, f32)>, Rgb)> = strokes.iter().filter_map(|s| Some((run_of(s, |&p| p)?, s.color))).collect();
    let total: f32 = runs.iter().map(|(run, _)| length(run)).sum();
    let part = |rank: usize| -> Vec<Stroke> {
        let (from, to) = (total * rank as f32 / count as f32, total * (rank + 1) as f32 / count as f32);
        let (mut part, mut before) = (Vec::new(), 0.0);
        for (run, color) in &runs {
            let after = before + length(run);
            if after > from && before < to {
                let piece = section(run, from - before, to - before);
                // A sliver at a cut would only be a bright dot.
                if length(&piece) > 0.005 || length(&piece) >= after - before {
                    part.push(Stroke::open(piece, *color));
                }
            }
            before = after;
        }
        part
    };
    let enough = |part: &[Stroke]| extent(part.iter().flat_map(|s| &s.points)) >= SMALLEST_PART;
    if (0..count).all(|r| enough(&part(r))) {
        part(rank)
    } else if rank == 0 {
        strokes.to_vec()
    } else {
        Vec::new()
    }
}

/// The piece of a line between two distances from its start.
fn section(run: &[(f32, f32)], from: f32, to: f32) -> Vec<(f32, f32)> {
    let (mut out, mut before) = (Vec::new(), 0.0);
    for w in run.windows(2) {
        let (a, b) = (w[0], w[1]);
        let step = (b.0 - a.0).hypot(b.1 - a.1);
        let after = before + step;
        if step > 0.0 && after > from && before < to {
            let at = |d: f32| {
                let t = ((d - before) / step).clamp(0.0, 1.0);
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            };
            if out.is_empty() {
                out.push(at(from));
            }
            out.push(at(to));
        }
        before = after;
    }
    out
}

fn length(run: &[(f32, f32)]) -> f32 {
    run.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum()
}

/// The parts of a line inside a window (left, bottom, right, top).
fn clip(points: &[(f32, f32)], [x0, y0, x1, y1]: [f32; 4]) -> Vec<Vec<(f32, f32)>> {
    let mut runs: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut open = false; // the last run still goes on
    for w in points.windows(2) {
        let ((ax, ay), (bx, by)) = (w[0], w[1]);
        let (dx, dy) = (bx - ax, by - ay);
        // Liang-Barsky: the share of the way that lies inside.
        let (mut from, mut to) = (0.0f32, 1.0f32);
        for (step, room) in [(-dx, ax - x0), (dx, x1 - ax), (-dy, ay - y0), (dy, y1 - ay)] {
            if step == 0.0 {
                if room < 0.0 {
                    to = -1.0;
                }
            } else if step < 0.0 {
                from = from.max(room / step);
            } else {
                to = to.min(room / step);
            }
        }
        if from > to {
            open = false;
            continue;
        }
        if !open || from > 0.0 {
            runs.push(vec![(ax + dx * from, ay + dy * from)]);
        }
        runs.last_mut().unwrap().push((ax + dx * to, ay + dy * to));
        open = to >= 1.0;
    }
    // Specks at the edge cost the laser a jump and show nothing.
    runs.retain(|run| extent(run) > 0.01);
    runs
}

/// The larger side of the points' bounding box.
fn extent<'a>(points: impl IntoIterator<Item = &'a (f32, f32)>) -> f32 {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in points {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    (x1 - x0).max(y1 - y0)
}

/// The last few seconds of pictures, for the wave.
#[derive(Default)]
pub struct Echo {
    past: VecDeque<(f32, Vec<Stroke>)>,
    points: usize,
}

impl Echo {
    /// Seconds it looks back at most.
    const LONGEST: f32 = 3.0;
    /// And points it keeps at most, so an endless picture fills no memory.
    const MOST_POINTS: usize = 400_000;

    pub fn clear(&mut self) {
        self.past.clear();
        self.points = 0;
    }

    pub fn remember(&mut self, time: f32, strokes: &[Stroke]) {
        if self.past.back().is_some_and(|(t, _)| time.is_nan() || time < *t) {
            self.clear(); // the clock was set back
        }
        self.points += weight(strokes);
        self.past.push_back((time, strokes.to_vec()));
        // Always keeps the newest one.
        while self.past.len() > 1 && (self.past[0].0 < time - Self::LONGEST - 0.1 || self.points > Self::MOST_POINTS) {
            let (_, old) = self.past.pop_front().unwrap();
            self.points -= weight(&old);
        }
    }

    /// The picture as it was at `time`, or the oldest one there is.
    fn at(&self, time: f32) -> Option<&[Stroke]> {
        // A delay of a whole number of ticks must not hop between two
        // pictures because of rounding, so a hair later still counts.
        let idx = self.past.partition_point(|(t, _)| *t <= time + 0.002).saturating_sub(1);
        self.past.get(idx).map(|(_, strokes)| &strokes[..])
    }
}

fn weight(strokes: &[Stroke]) -> usize {
    strokes.iter().map(|s| s.points.len() + 1).sum()
}

/// What a laser shows while it is being calibrated: a frame, a cross in the
/// middle, and its number. Each number has its own place, so they can be told
/// apart when all lasers aim at one surface.
pub fn test_picture(number: usize) -> Vec<Stroke> {
    let color = Rgb::from_hue(0.33 + number.saturating_sub(1) as f32 * 0.29).scaled(0.8);
    let e = PICTURE_EDGE;
    let mut strokes = vec![
        Stroke::closed(vec![(-e, -e), (e, -e), (e, e), (-e, e)], color),
        Stroke::open(vec![(-0.2, 0.0), (0.2, 0.0)], color),
        Stroke::open(vec![(0.0, 0.2), (0.0, -0.2)], color),
    ];
    // A digit in a box 2 wide and 4 high.
    let digit: &[(i8, i8)] = match number {
        1 => &[(0, 3), (1, 4), (1, 0)],
        2 => &[(0, 4), (2, 4), (2, 2), (0, 2), (0, 0), (2, 0)],
        3 => &[(0, 4), (2, 4), (1, 2), (2, 2), (2, 0), (0, 0)],
        4 => &[(1, 4), (0, 1), (2, 1), (2, 3), (2, 0)],
        5 => &[(2, 4), (0, 4), (0, 2), (2, 2), (2, 0), (0, 0)],
        6 => &[(2, 4), (0, 4), (0, 0), (2, 0), (2, 2), (0, 2)],
        7 => &[(0, 4), (2, 4), (1, 0)],
        8 => &[(0, 2), (0, 4), (2, 4), (2, 0), (0, 0), (0, 2), (2, 2)],
        _ => &[],
    };
    if !digit.is_empty() {
        strokes.push(Stroke::open(digit.iter().map(|&(x, y)| (-0.76 + (number - 1) as f32 * 0.2 + x as f32 * 0.06, 0.35 + y as f32 * 0.08)).collect(), color));
    }
    strokes
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb { r: 1.0, g: 0.0, b: 0.0 };

    fn row(places: &[f32]) -> Vec<LaserSetup> {
        places.iter().map(|&p| LaserSetup::new("L", Size::Large, p)).collect()
    }

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
    }

    #[test]
    fn calibration_mirrors_scales_turns_and_shifts() {
        let line = vec![Stroke::open(vec![(1.0, 0.0), (0.0, 1.0)], RED)];
        let c = Calibration { shift_x: 0.1, shift_y: -0.2, size: 0.5, turn: 90.0, mirror: true, brightness: 0.5, ..Default::default() };
        let out = c.apply(Cow::Borrowed(&line));
        // (1,0) → mirrored and halved (-0.5,0) → turned (0,-0.5) → shifted.
        assert!(close(out[0].points[0], (0.1, -0.7)), "{:?}", out[0].points);
        assert!(close(out[0].points[1], (-0.4, -0.2)), "{:?}", out[0].points);
        assert_eq!(out[0].color.r, 0.5);
        assert!(matches!(Calibration::default().apply(Cow::Borrowed(&line)), Cow::Borrowed(_)), "neutral changes nothing");
    }

    #[test]
    fn a_wide_picture_joins_up_at_the_seams() {
        let setups = row(&[1.0, -1.0, 0.0]); // the order of the list does not matter
        let lineup = Lineup::of(setups.iter());
        assert_eq!(lineup.order, [1, 2, 0]);
        let line = [Stroke::open(vec![(-1.0, 0.1), (1.0, 0.1)], RED)];
        for s in &setups {
            let piece = lineup.piece(s.place, 0.0, &line);
            assert_eq!(piece.len(), 1);
            assert!(close(piece[0].points[0], (-PICTURE_EDGE, 0.088)) && close(piece[0].points[1], (PICTURE_EDGE, 0.088)), "{piece:?}");
        }
        // What is on the left appears on the left laser only.
        let left = [Stroke::open(vec![(-0.9, -0.5), (-0.9, 0.5)], RED)];
        let shown: Vec<bool> = setups.iter().map(|s| !lineup.piece(s.place, 0.0, &left).is_empty()).collect();
        assert_eq!(shown, [false, true, false]);
    }

    #[test]
    fn a_line_through_the_picture_is_cut_at_its_edges() {
        let zigzag = [(-2.0, 0.0), (2.0, 0.0), (2.0, 0.5), (-2.0, 0.5)];
        let runs = clip(&zigzag, [-1.0, -1.0, 1.0, 1.0]);
        assert_eq!(runs.len(), 2);
        assert!(close(runs[0][0], (-1.0, 0.0)) && close(runs[0][1], (1.0, 0.0)));
        assert!(close(runs[1][0], (1.0, 0.5)) && close(runs[1][1], (-1.0, 0.5)));
        assert!(clip(&[(2.0, -1.0), (2.0, 1.0)], [-1.0, -1.0, 1.0, 1.0]).is_empty());
    }

    #[test]
    fn lasers_on_one_surface_share_all_lines_and_draw_none_twice() {
        let circle: Vec<_> = (0..60).map(|i| (i as f32 / 60.0 * std::f32::consts::TAU).sin_cos()).map(|(y, x)| (x * 0.6, y * 0.6)).collect();
        let picture = [Stroke::closed(circle, RED), Stroke::open(vec![(-0.7, -0.8), (0.7, -0.8)], RED)];
        let total: f32 = picture.iter().map(|s| length(&run_of(s, |&p| p).unwrap())).sum();
        for cut in [share, strip] {
            for count in 2..=4 {
                let parts: Vec<Vec<Stroke>> = (0..count).map(|rank| cut(rank, count, &picture)).collect();
                let lengths: Vec<f32> = parts.iter().map(|p| p.iter().map(|s| length(&s.points)).sum()).collect();
                assert!((lengths.iter().sum::<f32>() - total).abs() < 0.01, "{lengths:?} of {total}");
                assert!(lengths.iter().all(|&l| l > 0.1), "{lengths:?}");
            }
        }
        // `share` gives each the same amount and leaves no gaps in a line.
        let parts: Vec<Vec<Stroke>> = (0..3).map(|rank| share(rank, 3, &picture[..1])).collect();
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            assert!(close(*parts[a][0].points.last().unwrap(), parts[b][0].points[0]));
            assert!((length(&parts[a][0].points) - length(&parts[b][0].points)).abs() < 0.01);
        }
        // Too small to share: one draws it, instead of nobody.
        let small = [Stroke::open(vec![(0.0, 0.0), (0.2, 0.0)], RED)];
        assert_eq!((share(0, 3, &small).len(), share(1, 3, &small).len()), (1, 0));
    }

    #[test]
    fn leaning_makes_one_side_taller() {
        let edges = vec![Stroke::open(vec![(-0.5, 0.5), (0.5, 0.5)], RED)];
        let out = Calibration { lean_x: 0.2, ..Default::default() }.apply(Cow::Borrowed(&edges));
        let (left, right) = (out[0].points[0], out[0].points[1]);
        assert!(left.1 > 0.5 && right.1 < 0.5, "{left:?} {right:?}");
    }

    #[test]
    fn the_auto_mode_never_stacks_the_same_lines() {
        let orchestra = Orchestra { mode: Mode::Wave, overlay: true, ..Default::default() };
        assert!(!orchestra.next_modes().contains(&Mode::Same) && orchestra.next_modes().len() == 4);
        assert!(Orchestra { overlay: false, ..orchestra }.next_modes().contains(&Mode::Same));
    }

    #[test]
    fn the_wave_looks_back_and_forgets() {
        let mut echo = Echo::default();
        let picture = |i: i32| vec![Stroke::open(vec![(i as f32, 0.0)], RED)];
        for i in 0..1000 {
            echo.remember(i as f32 / 60.0, &picture(i));
        }
        assert!(echo.past.len() < 200);
        let shown = |t: f32| echo.at(t).unwrap()[0].points[0].0;
        assert_eq!(shown(999.5 / 60.0), 999.0);
        assert_eq!(shown(969.5 / 60.0), 969.0);
        assert_eq!(shown(0.0), echo.past[0].1[0].points[0].0, "too long ago: the oldest there is");
        echo.remember(1.0, &picture(7));
        assert_eq!(echo.past.len(), 1, "the clock was set back");
        // A flood does not fill the memory.
        let flood = vec![Stroke::open(vec![(0.0, 0.0); 100_000], RED)];
        for i in 0..50 {
            echo.remember(2.0 + i as f32 / 60.0, &flood);
        }
        assert!(echo.points <= Echo::MOST_POINTS && echo.past.len() < 5);
    }

    #[test]
    fn a_setup_survives_the_settings_file() {
        let mut setup = LaserSetup::new("Ganz links name=x", Size::Small, -1.25);
        setup.on = false;
        setup.calibration = Calibration { shift_x: 0.1, shift_y: -0.3, size: 0.7, width: 1.2, lean_x: 0.15, lean_y: -0.05, turn: -12.5, mirror: true, brightness: 0.4 };
        assert_eq!(LaserSetup::from_line(&setup.to_line()), setup);
        let orchestra = Orchestra { mode: Mode::Same, overlay: true, auto: false, wave_beats: 0.25, wide_height: 0.9 };
        assert_eq!(Orchestra::from_line(&orchestra.to_line()), orchestra);
        // Damaged lines give defaults, never numbers outside the limits.
        let odd = LaserSetup::from_line("size=? place=NaN shift_x=inf scale=-9 turn=abc brightness=1e30 name=\u{7}");
        assert_eq!((odd.place, odd.calibration.shift_x, odd.calibration.size, odd.calibration.turn), (0.0, 1.0, 0.2, 0.0));
        assert_eq!((odd.calibration.brightness, odd.name.as_str()), (1.0, "Laser"));
    }

    #[test]
    fn every_mode_is_found_by_its_name() {
        for mode in Mode::ALL {
            assert_eq!(Mode::find(mode.name()), Some(mode));
        }
        assert_eq!(Mode::find("breit"), Some(Mode::Wide));
        assert_eq!(Mode::find(""), None);
    }
}
