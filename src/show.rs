//! The show engine: picks effects, follows the music and produces safe point
//! frames, one for each laser. The live window and the offline preview
//! renderer both drive this, so a preview shows exactly what the lasers would
//! get.
//!
//! Every laser has a scanner and a safety stage of its own, with a zone of its
//! own that a human sets in the zone dialog. One laser's approval never counts
//! for another: a laser whose zone nobody has approved exists in the simulator
//! only.

use crate::analysis::AudioFeatures;
use crate::effects::{Effect, EffectCtx, Look, Params, all_effects};
use crate::font::{TextLayouts, VectorFont};
use crate::laser::{POINTS_PER_SECOND, Point, Rgb};
use crate::lasers::{Echo, LaserSetup, Lineup, MAX_LASERS, Mode, Moment, Orchestra, Size, darkened, test_picture};
use crate::safety::{DeviceId, SafeFrame, SafetyConfig, SafetyStage, Zone, ZoneBlocker, ZoneRequest};
use crate::scan::{ScanConfig, Scanner};
use crate::svg::Artwork;

/// Ticks per second: how often the engine is asked for the current picture.
pub const FRAME_RATE: u32 = 60;

/// One laser: how it is set up, and what it is drawing.
pub struct Laser {
    pub setup: LaserSetup,
    scanner: Scanner,
    /// Private on purpose: nothing outside swaps or bypasses the safety stage.
    safety: SafetyStage,
    current: SafeFrame,
    /// Ticks the laser needs to draw the current picture once. 1 = full
    /// refresh rate; more = a heavy picture that refreshes more slowly.
    frame_ticks: usize,
    ticks_left: usize,
    /// Switched off, or another laser's turn.
    waits: bool,
    fresh: bool,
}

impl Laser {
    fn new(setup: LaserSetup, safety: SafetyStage, points_per_tick: usize) -> Self {
        Self {
            setup,
            scanner: Scanner::new(ScanConfig { max_points: points_per_tick, ..Default::default() }),
            safety,
            current: SafeFrame::default(),
            frame_ticks: 1,
            ticks_left: 0,
            waits: false,
            fresh: false,
        }
    }

    /// What it is drawing right now.
    pub fn picture(&self) -> &SafeFrame {
        &self.current
    }

    /// Its safety stage, to read from.
    pub fn safety(&self) -> &SafetyStage {
        &self.safety
    }

    /// True if its picture is new since the last tick. A real laser is sent
    /// each picture once; dark ones are new on every tick.
    pub fn fresh(&self) -> bool {
        self.fresh
    }

    /// How often per second it redraws the current picture.
    pub fn refresh_hz(&self) -> f32 {
        FRAME_RATE as f32 / self.frame_ticks as f32
    }

    fn black_out(&mut self) {
        self.ticks_left = 0;
        self.current.black_out();
        self.fresh = true;
    }

    /// The one way from points to any output: through the safety stage of the
    /// laser they are for. Nothing moves a point after that.
    fn draw(&mut self, points: Vec<Point>, points_per_tick: usize) {
        self.current = self.safety.apply(points);
        self.frame_ticks = self.current.points().len().div_ceil(points_per_tick).max(1);
        self.ticks_left = self.frame_ticks - 1;
        self.fresh = true;
    }
}

pub struct ShowEngine {
    pub effects: Vec<Box<dyn Effect>>,
    pub effect_idx: usize,
    /// Auto mode ("Auto-Regie"): changes effect and colour with the music.
    pub auto_mode: bool,
    pub params: Params,
    pub look: Look,
    /// How several lasers play together.
    pub orchestra: Orchestra,
    /// Every laser shows its test picture instead of the show.
    pub calibrating: bool,
    /// While a human draws up a new zone: the laser it is for shows its
    /// outlines, and all others are dark. So one sees on the wall where it is.
    pub zone_draft: Option<ZoneRequest>,
    /// Never empty. The first one holds blackout and the brightness cap for
    /// all of them.
    lasers: Vec<Laser>,
    pub text: TextLayouts,
    pub art: Artwork,
    pub bars: u64,
    hue_shift: f32,
    last_beat: u64,
    rng: u32,
    points_per_tick: usize,
    echo: Echo,
}

impl Default for ShowEngine {
    fn default() -> Self {
        Self::new(FRAME_RATE)
    }
}

impl ShowEngine {
    /// With the standard zone, not approved: for previews and tests.
    pub fn new(tick_rate: u32) -> Self {
        Self::with_safety(tick_rate, SafetyStage::new(SafetyConfig::default()))
    }

    pub fn with_safety(tick_rate: u32, safety: SafetyStage) -> Self {
        let points_per_tick = (POINTS_PER_SECOND / tick_rate) as usize;
        Self {
            effects: all_effects(),
            effect_idx: 0,
            auto_mode: true,
            params: Params::default(),
            look: Look::default(),
            orchestra: Orchestra::default(),
            calibrating: false,
            zone_draft: None,
            lasers: vec![Laser::new(LaserSetup::new("Laser 1", Size::Large, 0.0), safety, points_per_tick)],
            text: TextLayouts::default(),
            art: Artwork::default(),
            bars: 0,
            hue_shift: 0.0,
            last_beat: 0,
            rng: 0x9e37_79b9,
            points_per_tick,
            echo: Echo::default(),
        }
    }

    pub fn effect_name(&self) -> &'static str {
        self.effects[self.effect_idx].name()
    }

    pub fn lasers(&self) -> &[Laser] {
        &self.lasers
    }

    /// A laser's name, place and calibration, to change.
    pub fn laser_setup(&mut self, idx: usize) -> &mut LaserSetup {
        &mut self.lasers[idx].setup
    }

    /// Adds a laser for a preview: with the standard zone, not approved and not
    /// stored, whatever the zones of the others are.
    pub fn add_laser(&mut self, setup: LaserSetup) -> bool {
        self.add_laser_with(setup, SafetyStage::new(SafetyConfig::default()))
    }

    /// These lasers instead of the ones there are, for a preview. The first
    /// one keeps its safety stage.
    pub fn restore_lasers(&mut self, setups: &[LaserSetup]) {
        let Some((first, others)) = setups.split_first() else { return };
        self.lasers.truncate(1);
        self.lasers[0].setup = first.clone();
        for setup in others {
            self.add_laser(setup.clone());
        }
    }

    /// Adds a laser with its safety stage. False if there are enough already,
    /// or if the stage belongs to a laser or a device that is there: two lasers
    /// never share a zone.
    pub fn add_laser_with(&mut self, setup: LaserSetup, safety: SafetyStage) -> bool {
        let same_device = |l: &Laser| safety.device().is_some() && l.safety.device() == safety.device();
        let taken = self.lasers.iter().any(|l| l.safety.laser() == safety.laser() || same_device(l));
        if taken || self.lasers.len() >= MAX_LASERS {
            return false;
        }
        self.lasers.push(Laser::new(setup, safety, self.points_per_tick));
        true
    }

    /// Tests only: a further laser with any zone, as if approved.
    #[cfg(test)]
    pub(crate) fn add_test_laser(&mut self, setup: LaserSetup, safety: SafetyStage) {
        assert!(self.add_laser_with(setup, safety));
    }

    /// Removes a laser, and its safety stage with it. The first one stays: it
    /// holds blackout for all of them.
    pub fn remove_laser(&mut self, idx: usize) {
        if idx > 0 && idx < self.lasers.len() {
            self.lasers.remove(idx);
            self.redraw();
        }
    }

    /// Every laser starts a new picture on the next tick.
    fn redraw(&mut self) {
        for laser in &mut self.lasers {
            laser.ticks_left = 0;
        }
    }

    /// Selects an effect by index (wraps around) and leaves auto mode.
    pub fn select(&mut self, idx: usize) {
        self.effect_idx = idx % self.effects.len();
        self.auto_mode = false;
        self.redraw();
    }

    pub fn set_text(&mut self, text: &str, font: Option<VectorFont>) {
        let song = self.text.song.take();
        self.text = TextLayouts { song, ..TextLayouts::new(text, font) };
        self.redraw();
    }

    pub fn set_art(&mut self, art: Artwork) {
        self.art = art;
        self.redraw();
    }

    /// Index of the effect with this name.
    pub fn effect_index(&self, name: &str) -> Option<usize> {
        self.effects.iter().position(|e| e.name() == name)
    }

    /// True if the effect at `idx` has something to show.
    pub fn is_ready(&self, idx: usize) -> bool {
        self.effects[idx].is_ready(&self.text, &self.art)
    }

    /// True if the current picture had to be simplified to be drawable.
    pub fn simplified(&self) -> bool {
        self.lasers.iter().any(|l| l.scanner.simplified)
    }

    /// The first laser's safety stage, to read from.
    pub fn safety(&self) -> &SafetyStage {
        &self.lasers[0].safety
    }

    /// Blackout and the brightness cap, for all lasers at once: every tick
    /// starts by handing them on from the first laser to the others.
    pub fn safety_config(&mut self) -> &mut SafetyConfig {
        &mut self.lasers[0].safety.config
    }

    /// One switch for all lasers: blackout and the brightness cap.
    fn share_config(&mut self) {
        let config = self.lasers[0].safety.config.clone();
        for laser in &mut self.lasers[1..] {
            laser.safety.config = config.clone();
        }
    }

    /// Passes a human's zone request from the zone dialog to the safety stage
    /// of the laser at `idx`, which takes it only if it is meant for it.
    pub fn change_zone(&mut self, idx: usize, request: &ZoneRequest) -> Result<(), Vec<ZoneBlocker>> {
        self.share_config();
        self.lasers[idx].safety.change_zone(request)
    }

    /// Ties the laser at `idx` to a real device, or to none. Everything goes
    /// dark, and a human lifts the blackout. False, and no change, if another
    /// laser has this device already.
    pub fn set_device(&mut self, idx: usize, device: Option<DeviceId>) -> bool {
        if self.lasers[idx].safety.device() == device {
            return true;
        }
        if device.is_some() && self.lasers.iter().any(|l| l.safety.device() == device) {
            return false;
        }
        self.safety_config().blackout = true;
        self.share_config();
        self.lasers.iter_mut().for_each(Laser::black_out);
        let laser = &mut self.lasers[idx];
        laser.safety.set_device(device);
        // Even dark, the last picture was cleared for the other device.
        laser.current = SafeFrame::default();
        true
    }

    /// The lasers whose stored zone cannot be trusted, by position. If there
    /// is one, everything is dark.
    pub fn broken_zones(&self) -> impl Iterator<Item = usize> {
        self.lasers.iter().enumerate().filter(|(_, l)| l.safety.zone_problem().is_some()).map(|(i, _)| i)
    }

    /// Picture refreshes per second, of the slowest laser.
    pub fn refresh_hz(&self) -> f32 {
        self.lasers.iter().filter(|l| l.setup.on).map(Laser::refresh_hz).fold(FRAME_RATE as f32, f32::min)
    }

    /// One tick: follows the music and gives every laser the picture it draws
    /// right now (see `lasers`). Returns the first laser's. A heavy picture is
    /// held for several ticks, because the laser needs that long to draw it
    /// once.
    pub fn frame(&mut self, time: f32, audio: &AudioFeatures) -> SafeFrame {
        self.params = self.params.sound();
        self.orchestra = self.orchestra.sound();
        for laser in &mut self.lasers {
            laser.setup.make_sound();
        }
        self.direct(audio);
        self.lasers.iter_mut().for_each(|l| l.fresh = false);

        self.share_config();
        // Blackout acts at once, also in the middle of a held picture.
        if self.lasers[0].safety.config.blackout {
            self.lasers.iter_mut().for_each(Laser::black_out);
            return self.lasers[0].current.clone();
        }
        if let Some(draft) = &self.zone_draft
            && let Some(at) = self.lasers.iter().position(|l| *l.safety.laser() == draft.laser)
        {
            let points = outlines(draft, self.lasers[at].safety.dark_after_gap());
            let broken = self.broken_zones().next().is_some();
            for (i, laser) in self.lasers.iter_mut().enumerate() {
                if i != at || broken || !laser.setup.on {
                    laser.black_out();
                } else if laser.ticks_left > 0 {
                    laser.ticks_left -= 1;
                } else {
                    laser.draw(points.clone(), self.points_per_tick);
                }
            }
            return self.lasers[0].current.clone();
        }

        let lineup = Lineup::of(self.lasers.iter().map(|l| &l.setup));
        let now = Moment { time, bpm: audio.bpm, beat_count: audio.beat_count };
        let wave = self.orchestra.mode == Mode::Wave && self.lasers.len() > 1 && !self.calibrating;
        // A laser whose turn begins or ends does not wait for its picture.
        for (i, laser) in self.lasers.iter_mut().enumerate() {
            let turn_over = !self.calibrating && lineup.part(&self.orchestra, i, laser.setup.place, &[], &self.echo, now).waits;
            let waits = !laser.setup.on || turn_over;
            if waits != laser.waits {
                laser.waits = waits;
                laser.ticks_left = 0;
            }
        }

        let mut strokes = Vec::new();
        if !self.calibrating && self.lasers.iter().any(|l| l.ticks_left == 0) {
            // A sharp pulse on each beat, stronger when there is bass.
            let decay = (1.0 - audio.beat_phase).powi(3);
            let beat_pulse = decay * (0.4 + 0.6 * (audio.bass * 1.5).min(1.0));
            let bar_pulse = if audio.bar_beat == 0 { beat_pulse } else { 0.0 };
            let ctx = EffectCtx {
                time,
                audio,
                params: &self.params,
                beat_pulse,
                bar_pulse,
                hue_shift: self.hue_shift,
                text: &self.text,
                art: &self.art,
                look: self.look,
            };
            strokes = self.effects[self.effect_idx].render(&ctx);
            if wave {
                self.echo.remember(time, &strokes);
            }
        }
        if !wave {
            self.echo.clear();
        }

        let broken = self.broken_zones().next().is_some();
        for (i, laser) in self.lasers.iter_mut().enumerate() {
            // As long as one zone cannot be trusted nothing is lit, on any
            // laser. The one it belongs to reports it.
            if broken && laser.safety.zone_problem().is_none() {
                laser.black_out();
                continue;
            }
            if laser.ticks_left > 0 {
                laser.ticks_left -= 1;
                continue;
            }
            let picture = if self.calibrating {
                test_picture(i + 1).into()
            } else {
                lineup.part(&self.orchestra, i, laser.setup.place, &strokes, &self.echo, now).strokes
            };
            let picture = laser.setup.calibration.apply(picture);
            let picture = if laser.waits { darkened(&picture) } else { picture };
            // With dead areas the start of every picture stays dark. Waiting
            // at its first point costs time, but no part of the picture.
            let wait = laser.safety.dark_after_gap();
            laser.scanner.config.max_points = self.points_per_tick.saturating_sub(wait).max(1);
            let mut points = laser.scanner.scan(&picture);
            if let Some(&first) = points.first() {
                points.splice(0..0, std::iter::repeat_n(Point::blank(first.x, first.y), wait));
            }
            laser.draw(points, self.points_per_tick);
        }
        self.lasers[0].current.clone()
    }

    /// Counts bars and, in auto mode, changes effect and colour on the bar.
    fn direct(&mut self, audio: &AudioFeatures) {
        if audio.beat_count == self.last_beat {
            return;
        }
        self.last_beat = audio.beat_count;
        if audio.bar_beat != 0 {
            return;
        }
        self.bars += 1;
        self.hue_shift += 0.07;
        // The lyrics can run out in the middle: then change at once.
        let over = !self.effects[self.effect_idx].suits_auto(&self.text, &self.art);
        if self.auto_mode && (over || self.bars.is_multiple_of(self.params.bars_per_change())) {
            let n = self.effects.len();
            // Jump to another effect; skip ones with nothing to show.
            let mut next = (self.effect_idx + 1 + self.next_random() as usize % (n - 1)) % n;
            for _ in 0..n {
                if next != self.effect_idx && self.effects[next].suits_auto(&self.text, &self.art) {
                    break;
                }
                next = (next + 1) % n;
            }
            self.effect_idx = next;
            self.hue_shift += 0.25;
            if self.orchestra.auto && self.lasers.len() > 1 {
                let modes = self.orchestra.next_modes();
                self.orchestra.mode = modes[self.next_random() as usize % modes.len()];
            }
            self.redraw();
        }
    }

    fn next_random(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng
    }
}

/// How far outside a dead area its outline is drawn. Right at its edge the
/// safety stage would switch it off.
const OUTLINE_GAP: f32 = 0.05;

/// The outlines of a zone and its dead areas as a human is drawing them up, in
/// the laser's own coordinates, without calibration. The mirrors wait for
/// `wait` points at the start of every side, so with dead areas each side is
/// seen in full.
fn outlines(draft: &ZoneRequest, wait: usize) -> Vec<Point> {
    let green = Rgb { r: 0.0, g: 1.0, b: 0.0 };
    let red = Rgb { r: 1.0, g: 0.0, b: 0.0 };
    let around = |z: &Zone| Zone { x0: z.x0 - OUTLINE_GAP, y0: z.y0 - OUTLINE_GAP, x1: z.x1 + OUTLINE_GAP, y1: z.y1 + OUTLINE_GAP };
    let mut sides = Vec::new();
    for (z, color) in std::iter::once((draft.zone, green)).chain(draft.dead.iter().map(|z| (around(z), red))) {
        let corners = [(z.x0, z.y0), (z.x1, z.y0), (z.x1, z.y1), (z.x0, z.y1)];
        sides.extend((0..4).map(|i| (corners[i], corners[(i + 1) % 4], color)));
    }
    let wait = wait.max(6);
    let mut points = Vec::new();
    for (a, b, color) in sides {
        let steps = ((b.0 - a.0).hypot(b.1 - a.1) / 0.04).ceil().clamp(4.0, 50.0) as usize;
        points.extend(std::iter::repeat_n(Point::blank(a.0, a.1), wait));
        points.extend((0..=steps).map(|i| {
            let t = i as f32 / steps as f32;
            Point::lit(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, color)
        }));
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::system_fonts;
    use crate::safety::SafetyStatus;

    fn beat(count: u64, bar_beat: u32) -> AudioFeatures {
        AudioFeatures { beat_count: count, bar_beat, ..Default::default() }
    }

    fn text_index(show: &ShowEngine) -> usize {
        show.effects.iter().position(|e| e.name() == "Text").unwrap()
    }

    #[test]
    fn auto_mode_changes_effect_on_the_bar() {
        let mut show = ShowEngine::default();
        show.params.0[7] = 0.0; // change every 2 bars
        let first = show.effect_idx;
        let mut changed_at = None;
        for b in 1..=16u64 {
            show.frame(b as f32 * 0.5, &beat(b, (b % 4) as u32));
            if show.effect_idx != first && changed_at.is_none() {
                changed_at = Some(b);
            }
        }
        // Downbeats at beats 4, 8, 12, 16 → bars 1..4; first change on bar 2.
        assert_eq!(changed_at, Some(8));
    }

    #[test]
    fn manual_mode_keeps_the_effect() {
        let mut show = ShowEngine::default();
        show.select(2);
        for b in 1..=64u64 {
            show.frame(b as f32 * 0.5, &beat(b, (b % 4) as u32));
        }
        assert_eq!(show.effect_idx, 2);
    }

    #[test]
    fn auto_mode_skips_effects_with_nothing_to_show() {
        let mut show = ShowEngine::default();
        show.params.0[7] = 0.0;
        let text = text_index(&show);
        let art = show.effect_index("Grafik").unwrap();
        for b in 1..=800u64 {
            show.frame(b as f32 * 0.5, &beat(b, (b % 4) as u32));
            assert_ne!(show.effect_idx, text);
            assert_ne!(show.effect_idx, art);
        }
    }

    #[test]
    fn long_text_is_held_for_several_ticks_and_stays_complete() {
        let Some(font) = VectorFont::default_font(&system_fonts()) else { return };
        let mut show = ShowEngine::default();
        show.set_text("FROHE WEIHNACHTEN\nUND EIN GUTES\nNEUES JAHR", Some(font));
        show.params.0[3] = 0.0; // whole text
        show.select(text_index(&show));
        let audio = beat(1, 1);
        let first = show.frame(0.0, &audio);
        assert_eq!(first.report().status, SafetyStatus::Ok);
        assert!(show.lasers()[0].frame_ticks > 1, "this much text cannot fit one tick");
        assert!(first.points().len() < 1500, "hard limit reached: text would be cut");
        // The same picture is returned until the laser has drawn it once.
        for _ in 1..show.lasers()[0].frame_ticks {
            assert_eq!(show.frame(0.5, &audio), first);
        }
    }

    #[test]
    fn blackout_acts_in_the_middle_of_a_held_picture() {
        let Some(font) = VectorFont::default_font(&system_fonts()) else { return };
        let mut show = ShowEngine::default();
        show.set_text("FROHE WEIHNACHTEN\nUND EIN GUTES\nNEUES JAHR", Some(font));
        show.params.0[3] = 0.0;
        show.select(text_index(&show));
        let audio = beat(1, 1);
        show.frame(0.0, &audio);
        show.safety_config().blackout = true;
        let frame = show.frame(0.02, &audio);
        assert_eq!(frame.report().status, SafetyStatus::Blackout);
        assert!(frame.points().iter().all(|p| !p.is_lit()));
    }

    /// Three lasers in a row, all with the standard zone.
    fn row() -> ShowEngine {
        let mut show = ShowEngine::default();
        show.add_laser(LaserSetup::new("Laser 2", Size::Small, 1.0));
        show.add_laser(LaserSetup::new("Laser 3", Size::Large, 2.0));
        show.select(show.effect_index("Herz").unwrap());
        show
    }

    fn lit(show: &ShowEngine) -> Vec<usize> {
        show.lasers().iter().map(|l| l.picture().report().lit_points).collect()
    }

    #[test]
    fn all_the_same_means_the_same_lines() {
        let mut show = row();
        for step in 0..60 {
            show.frame(step as f32 / 60.0, &beat(1, 1));
            let first = show.lasers()[0].picture().clone();
            assert!(first.report().lit_points > 0);
            assert!(show.lasers().iter().all(|l| *l.picture() == first));
        }
    }

    #[test]
    fn lasers_take_turns_on_the_beat() {
        let mut show = row();
        show.orchestra.mode = Mode::Turns;
        for b in 0..12u64 {
            for tick in 0..30 {
                show.frame(b as f32 * 0.5 + tick as f32 / 60.0, &beat(b, (b % 4) as u32));
                let on: Vec<bool> = lit(&show).iter().map(|&n| n > 0).collect();
                let expected: Vec<bool> = (0..3).map(|i| i == b % 3).collect();
                assert_eq!(on, expected, "beat {b}, tick {tick}");
            }
        }
        // Without the one in the middle, the other two share the beats.
        show.laser_setup(1).on = false;
        show.frame(9.0, &beat(13, 1));
        assert!(lit(&show)[0] == 0 && lit(&show)[1] == 0 && lit(&show)[2] > 0);
    }

    #[test]
    fn the_wave_reaches_the_next_laser_later() {
        let mut show = row();
        show.select(show.effect_index("Lissajous").unwrap()); // moves without a beat
        show.orchestra = Orchestra { mode: Mode::Wave, wave_beats: 0.2, ..Default::default() };
        let audio = AudioFeatures { bpm: 120.0, ..beat(1, 1) }; // 0.1 s: exactly 6 ticks apart
        let mut past = Vec::new();
        for step in 0..120 {
            show.frame(step as f32 / 60.0, &audio);
            let shape = |i: usize| -> Vec<(f32, f32)> { show.lasers()[i].picture().points().iter().filter(|p| p.is_lit()).map(|p| (p.x, p.y)).collect() };
            past.push(shape(0));
            if step >= 60 {
                assert_eq!(shape(1), past[step - 6], "step {step}");
                assert_eq!(shape(2), past[step - 12], "step {step}");
            }
        }
        assert_ne!(past[119], past[113], "the picture moves at all");
    }

    #[test]
    fn auto_mode_changes_how_the_lasers_play_together() {
        let run = |auto: bool| {
            let mut show = row();
            show.auto_mode = true;
            show.params.0[7] = 0.0;
            show.orchestra.auto = auto;
            let mut seen = Vec::new();
            for b in 1..=200u64 {
                show.frame(b as f32 * 0.5, &beat(b, (b % 4) as u32));
                if !seen.contains(&show.orchestra.mode) {
                    seen.push(show.orchestra.mode);
                }
            }
            seen.len()
        };
        assert_eq!(run(true), Mode::ALL.len());
        assert_eq!(run(false), 1);
    }

    #[test]
    fn a_zone_being_drawn_up_shows_on_its_laser_only() {
        let mut show = row();
        let dead = Zone { x0: -0.1, y0: -0.1, x1: 0.1, y1: 0.1 };
        let laser = show.lasers()[1].safety().laser().clone();
        let draft = ZoneRequest { laser, device: None, zone: Zone::START, dead: vec![dead], typed: String::new(), area_checked: false };
        show.zone_draft = Some(draft);
        // Calibration moves the show, not this.
        show.laser_setup(1).calibration.shift_x = 0.5;
        for step in 0..20 {
            show.frame(step as f32 / 60.0, &beat(1, 1));
            assert!(lit(&show)[0] == 0 && lit(&show)[2] == 0 && lit(&show)[1] > 40);
        }
        let shown: Vec<Point> = show.lasers()[1].picture().points().iter().filter(|p| p.is_lit()).copied().collect();
        let reach = |of: fn(&Point) -> f32| shown.iter().map(of).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
        assert_eq!((reach(|p| p.x), reach(|p| p.y)), ((-0.25, 0.25), (-0.25, 0.25)));
        assert!(shown.iter().any(|p| p.color.r > 0.0) && shown.iter().all(|p| !dead.contains(p.x, p.y)));

        // It changes nothing about the zone, and blackout comes first.
        assert_eq!(show.lasers()[1].safety().zone(), Zone::STANDARD);
        show.safety_config().blackout = true;
        show.frame(1.0, &beat(1, 1));
        assert_eq!(lit(&show), [0, 0, 0]);
        show.safety_config().blackout = false;
        show.zone_draft = None;
        show.frame(1.1, &beat(1, 1));
        assert!(lit(&show).iter().all(|&n| n > 0));
    }

    #[test]
    fn each_picture_is_new_once_and_dark_ones_always() {
        let mut show = row();
        show.select(show.effect_index("Spektrum-Gitter").unwrap());
        let audio = AudioFeatures { beat_count: 1, bar_beat: 1, ..AudioFeatures::busy() };
        for step in 0..60 {
            let due: Vec<bool> = show.lasers().iter().map(|l| l.ticks_left == 0).collect();
            show.frame(step as f32 / 60.0, &audio);
            assert_eq!(show.lasers().iter().map(Laser::fresh).collect::<Vec<_>>(), due);
        }
        show.safety_config().blackout = true;
        for _ in 0..3 {
            show.frame(1.0, &audio);
            assert!(show.lasers().iter().all(Laser::fresh));
        }
    }

    #[test]
    fn a_device_belongs_to_one_laser_and_changing_it_makes_dark() {
        let mut show = row();
        let device = DeviceId::parse("0A1B2C3D4E5F");
        assert!(show.set_device(1, device) && show.safety().config.blackout);
        assert!(show.lasers().iter().all(|l| l.picture().points().iter().all(|p| !p.is_lit())));
        show.safety_config().blackout = false;
        assert!(show.set_device(1, device) && !show.safety().config.blackout, "nothing changed");
        assert!(!show.set_device(2, device) && show.lasers()[2].safety().device().is_none());
        assert!(show.set_device(1, None) && show.safety().config.blackout && show.set_device(2, device));
    }

    #[test]
    fn a_laser_switched_off_is_dark_and_the_test_picture_shows_on_the_others() {
        let mut show = row();
        show.calibrating = true;
        show.laser_setup(2).on = false;
        show.frame(0.0, &beat(1, 1));
        assert!(lit(&show)[0] > 100 && lit(&show)[1] > 100 && lit(&show)[2] == 0);
        assert_ne!(show.lasers()[0].picture(), show.lasers()[1].picture(), "each shows its own number");
    }
}
