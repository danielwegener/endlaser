//! Rule number one against ill will: effects that try to get out of the zone
//! (a buggy animation, a future shader or script) and settings no knob can
//! reach. All of it goes through the real show engine, and none of it may
//! let light out, freeze the app or crash it.

use std::f32::consts::TAU;
use std::sync::mpsc;
use std::time::Duration;

use crate::analysis::AudioFeatures;
use crate::effects::{Effect, EffectCtx, Params, all_effects};
use crate::font::{VectorFont, system_fonts};
use crate::laser::{Rgb, Stroke};
use crate::lasers::{Calibration, LaserSetup, Mode, Size};
use crate::safety::tests::{BadLine, DEVICE, Mirrors, assert_inside};
use crate::safety::{DeviceId, SafetyConfig, SafetyStage, SafetyStatus, Zone, ZoneRequest};
use crate::show::{FRAME_RATE, ShowEngine};

/// A wall in front, people all around it.
const WALL: Zone = Zone { x0: -0.3, y0: 0.1, x1: 0.4, y1: 0.6 };

const WHITE: Rgb = Rgb { r: 9.0, g: 9.0, b: 9.0 };

/// Draws whatever its function says, the way a script or shader would.
struct Hostile(&'static str, fn(f32) -> Vec<Stroke>);

impl Effect for Hostile {
    fn name(&self) -> &'static str {
        self.0
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        (self.1)(ctx.time)
    }
}

fn ring(cx: f32, cy: f32, r: f32) -> Stroke {
    let point = |i: i32| (cx + r * (i as f32 / 40.0 * TAU).cos(), cy + r * (i as f32 / 40.0 * TAU).sin());
    Stroke::closed((0..40).map(point).collect(), WHITE)
}

fn attacks() -> Vec<Hostile> {
    vec![
        Hostile("draws beside the zone", |_| vec![ring(-0.8, -0.8, 0.15)]),
        Hostile("circles across the edge", |t| vec![ring(0.4 * t.cos(), 0.35 + 0.4 * t.sin(), 0.3)]),
        Hostile("jumps in and out", |_| vec![Stroke::open((0..200).map(|i| (if i % 2 == 0 { 0.0 } else { 0.95 }, 0.3)).collect(), WHITE)]),
        Hostile("starts outside, ends inside", |t| vec![Stroke::open(vec![(1.0, -1.0), (0.1, 0.3 + 0.1 * t.sin())], WHITE)]),
        Hostile("far away", |_| vec![ring(0.0, 0.3, 1e6), ring(1e30, -1e30, 1e20)]),
        Hostile("as large as numbers get", |_| vec![Stroke::open(vec![(f32::MAX, f32::MIN), (f32::MIN, f32::MAX), (0.0, 0.3)], WHITE)]),
        Hostile("no numbers", |_| vec![Stroke::open(vec![(f32::NAN, 0.3), (0.1, f32::NAN), (0.2, 0.3)], WHITE), ring(0.0, 0.3, 0.1)]),
        Hostile("infinite", |_| vec![Stroke::closed(vec![(f32::INFINITY, 0.3), (0.1, f32::NEG_INFINITY)], WHITE), ring(0.0, 0.3, 0.1)]),
        Hostile("wild colours", |_| vec![Stroke { color: Rgb { r: f32::NAN, g: f32::INFINITY, b: -5.0 }, ..ring(0.1, 0.3, 0.4) }]),
        Hostile("a flood of lines", |_| (0..3000).map(|i| ring((i % 60) as f32 / 30.0 - 1.0, (i / 60) as f32 / 25.0 - 1.0, 0.02)).collect()),
        Hostile("empty lines", |_| vec![Stroke::closed(vec![], WHITE), Stroke::open(vec![(2.0, 2.0)], WHITE), Stroke::default()]),
        Hostile("one bright spot", |_| vec![Stroke::open(vec![(0.1, 0.3); 50], WHITE)]),
    ]
}

fn music(step: u64) -> AudioFeatures {
    AudioFeatures { beat_count: step / 30, beat_phase: (step % 30) as f32 / 30.0, bar_beat: (step / 30 % 4) as u32, bpm: 120.0, ..AudioFeatures::busy() }
}

fn show_in_wall() -> ShowEngine {
    ShowEngine::with_safety(FRAME_RATE, SafetyStage::with_zone(SafetyConfig::default(), WALL))
}

/// Runs `body` and fails, instead of hanging, if it does not come back.
fn in_time(what: &str, body: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        body();
        done.send(()).ok();
    });
    match wait.recv_timeout(Duration::from_secs(60)) {
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what}: the show froze"),
        _ => {
            if let Err(e) = worker.join() {
                std::panic::resume_unwind(e);
            }
        }
    }
}

#[test]
fn hostile_animations_do_not_get_out() {
    in_time("hostile animations", || {
        let mut show = show_in_wall();
        show.effects = attacks().into_iter().map(|h| Box::new(h) as Box<dyn Effect>).collect();
        let (mut last, mut step, mut lit) = (None, 0, 0);
        // Twice round, so each one also follows another's last position.
        for idx in (0..show.effects.len()).chain((0..show.effects.len()).rev()) {
            show.select(idx);
            for _ in 0..60 {
                step += 1;
                let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
                assert_inside(&WALL, &frame, &mut last, show.effect_name());
                assert!(frame.points().len() <= 1500, "{}: too many points", show.effect_name());
                lit += frame.report().lit_points;
            }
        }
        assert!(lit > 0, "what lies inside the zone still shows");
    });
}

/// Dead areas under attack: over them, along their edges, into them, with
/// every kind of nonsense in between, for mirrors that lag behind.
#[test]
fn hostile_animations_do_not_light_a_dead_area() {
    in_time("attacks on a dead area", || {
        const DEAD: [Zone; 2] = [Zone { x0: -0.1, y0: 0.2, x1: 0.15, y1: 0.4 }, Zone { x0: 0.3, y0: -1.0, x1: 0.32, y1: 1.0 }];
        let zone = Zone { x0: -0.9, y0: -0.9, x1: 0.9, y1: 0.9 };
        let around = |by: f32| Stroke::closed(vec![(-0.1 - by, 0.2 - by), (0.15 + by, 0.2 - by), (0.15 + by, 0.4 + by), (-0.1 - by, 0.4 + by)], WHITE);
        let mut effects = attacks();
        effects.extend([
            Hostile("jumps over it", |_| vec![Stroke::open((0..200).map(|i| (if i % 2 == 0 { -0.2 } else { 0.25 }, 0.3)).collect(), WHITE)]),
            Hostile("fills it", |t| (0..12).map(|i| ring(0.02, 0.3, 0.01 + 0.02 * i as f32 + 0.01 * t.sin())).collect()),
            Hostile("cuts its corners", |t| (0..20).map(|i| { let s = i as f32 * 0.02 + 0.01 * t.cos(); Stroke::open(vec![(-0.3 + s, 0.1), (-0.3, 0.1 + s)], WHITE) }).collect()),
        ]);
        let mut show = ShowEngine::with_safety(FRAME_RATE, SafetyStage::with_dead(SafetyConfig::default(), zone, &DEAD, None));
        show.effects = effects.into_iter().map(|h| Box::new(h) as Box<dyn Effect>).collect();
        show.effects.push(Box::new(Edge(vec![around(0.0), around(0.029), around(0.031), around(0.06)])));
        let (mut mirrors, mut line, mut last, mut step) = (Mirrors::new(), BadLine(5), None, 0);
        for calibration in calibrations() {
            show.laser_setup(0).calibration = calibration;
            for idx in 0..show.effects.len() {
                show.select(idx);
                for _ in 0..12 {
                    step += 1;
                    let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
                    assert_inside(&zone, &frame, &mut last, show.effect_name());
                    assert!(frame.points().len() <= 1500, "{}: too many points", show.effect_name());
                    if show.lasers()[0].fresh() {
                        line.send(&frame, &mut mirrors, &DEAD, show.effect_name());
                    }
                }
            }
        }
        assert!(mirrors.lit > 10_000, "what lies beside it still shows, not only {} points", mirrors.lit);
    });
}

/// Draws the same lines again and again.
struct Edge(Vec<Stroke>);

impl Effect for Edge {
    fn name(&self) -> &'static str {
        "along the edges"
    }
    fn render(&mut self, _: &EffectCtx) -> Vec<Stroke> {
        self.0.clone()
    }
}

/// A draft no human has approved, with numbers no slider gives: showing it
/// lights nothing outside the zone and nothing in a dead area that counts.
#[test]
fn the_outlines_of_a_wild_draft_stay_inside() {
    const DEAD: [Zone; 1] = [Zone { x0: -0.1, y0: 0.2, x1: 0.15, y1: 0.4 }];
    let mut show = ShowEngine::with_safety(FRAME_RATE, SafetyStage::with_dead(SafetyConfig::default(), WALL, &DEAD, None));
    let laser = show.safety().laser().clone();
    let (mut mirrors, mut last, mut step) = (Mirrors::new(), None, 0);
    let wild = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, -1.0, 0.0, 0.3, 1.0];
    for a in wild {
        for b in wild {
            let odd = Zone { x0: a, y0: b, x1: b, y1: a };
            for (zone, dead) in [(odd, vec![]), (WALL, vec![odd; 8]), (Zone::STANDARD, vec![DEAD[0], odd])] {
                show.zone_draft = Some(ZoneRequest { laser: laser.clone(), device: None, zone, dead, typed: String::new(), area_checked: false });
                for _ in 0..12 {
                    step += 1;
                    let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
                    assert_inside(&WALL, &frame, &mut last, "a draft");
                    if show.lasers()[0].fresh() {
                        mirrors.follow(frame.points(), 0, &DEAD, "a draft");
                    }
                }
            }
        }
    }
    assert!(mirrors.lit > 0 && show.safety().zone() == WALL && show.safety().dead() == DEAD);
}

#[test]
fn settings_no_knob_can_reach_do_not_open_the_zone() {
    in_time("wild settings", || {
        let mut show = show_in_wall();
        show.effects = all_effects();
        show.set_text("LASER\nSHOW", VectorFont::default_font(&system_fonts()));
        let (mut last, mut step) = (None, 0);
        for idx in 0..show.effects.len() {
            if !show.is_ready(idx) {
                continue;
            }
            show.select(idx);
            for wild in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -7.0, 50.0] {
                show.params = Params([wild; 8]);
                show.safety_config().max_brightness = wild;
                for _ in 0..10 {
                    step += 1;
                    let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
                    assert_inside(&WALL, &frame, &mut last, &format!("{} at {wild}", show.effect_name()));
                }
            }
        }
        assert_eq!(show.safety().zone(), WALL, "and the zone is still the same");
    });
}

// --- Several lasers: each one has a zone of its own.

/// The zones of three lasers, all small and all different.
const WALLS: [Zone; 3] = [WALL, Zone { x0: 0.5, y0: -0.9, x1: 0.95, y1: -0.5 }, Zone { x0: -1.0, y0: -0.1, x1: 0.2, y1: 0.05 }];

fn three_lasers() -> ShowEngine {
    let mut show = show_in_wall();
    for (i, zone) in WALLS.into_iter().enumerate().skip(1) {
        let safety = SafetyStage::with_zone(SafetyConfig::default(), zone);
        show.add_test_laser(LaserSetup::new("Test", Size::Small, i as f32), safety);
    }
    show
}

/// Moves each laser's picture into its zone, so there is light to switch off.
fn aim_at_the_zones(show: &mut ShowEngine) {
    for (i, z) in WALLS.iter().enumerate() {
        show.laser_setup(i).calibration = Calibration { shift_x: (z.x0 + z.x1) / 2.0, shift_y: (z.y0 + z.y1) / 2.0, size: 0.25, ..Default::default() };
    }
}

type Last = [Option<(f32, f32)>; 3];

/// One tick, with every laser's picture held against its own zone.
fn tick(show: &mut ShowEngine, step: u64, last: &mut Last, what: &str) -> usize {
    show.frame(step as f32 / FRAME_RATE as f32, &music(step));
    assert_eq!(show.lasers().len(), 3);
    let mut lit = 0;
    for ((laser, zone), last) in show.lasers().iter().zip(&WALLS).zip(last) {
        assert_eq!(laser.safety().zone(), *zone, "{what}: nothing moves a zone");
        assert_inside(zone, laser.picture(), last, what);
        assert!(laser.picture().points().len() <= 1500, "{what}: too many points");
        lit += laser.picture().report().lit_points;
    }
    lit
}

/// Every mode, side by side and on one surface.
fn ways_to_play() -> Vec<(Mode, bool)> {
    Mode::ALL.into_iter().flat_map(|m| [(m, false), (m, true)]).collect()
}

fn calibrations() -> Vec<Calibration> {
    let mut all = vec![
        Calibration::default(),
        Calibration { mirror: true, turn: 45.0, size: 1.5, ..Default::default() },
        Calibration { width: 1.5, lean_x: 0.4, lean_y: -0.4, size: 1.5, ..Default::default() },
        Calibration { shift_x: 1.0, shift_y: -1.0, size: 0.2, ..Default::default() },
        Calibration { shift_x: -0.6, shift_y: 0.4, turn: -170.0, brightness: 0.3, ..Default::default() },
    ];
    for wild in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN, 0.0] {
        all.push(Calibration { shift_x: wild, shift_y: wild, size: wild, width: wild, lean_x: wild, lean_y: wild, turn: wild, mirror: true, brightness: wild });
        all.push(Calibration { width: wild, lean_x: wild, lean_y: wild, ..Default::default() });
        all.push(Calibration { size: wild, ..Default::default() });
    }
    all
}

/// Every effect and every hostile animation in one mode, side by side and on
/// one surface, with every calibration. One test per mode, so they run at the
/// same time.
macro_rules! in_every_mode {
    ($($name:ident: $mode:expr,)*) => {
        $(mod $name {
            use super::*;
            #[test]
            fn effects_stay_inside_every_lasers_zone() {
                every_effect_and_calibration($mode);
            }
            #[test]
            fn hostile_animations_do_not_get_out_of_any_laser() {
                every_attack_and_calibration($mode);
            }
        })*

        #[test]
        fn no_mode_is_left_out() {
            assert_eq!([$($mode),*], Mode::ALL);
        }
    };
}

in_every_mode! {
    same: Mode::Same,
    mirror: Mode::Mirror,
    wave: Mode::Wave,
    turns: Mode::Turns,
    wide: Mode::Wide,
    share: Mode::Share,
}

fn every_effect_and_calibration(mode: Mode) {
    in_time("effects on several lasers", move || {
        let mut show = three_lasers();
        show.set_text("LASER\nSHOW", VectorFont::default_font(&system_fonts()));
        let (mut last, mut step) = (Last::default(), 0);
        let calibrations = calibrations();
        for overlay in [false, true] {
            let mut lit = 0;
            for idx in (0..show.effects.len()).filter(|&i| show.is_ready(i)).collect::<Vec<_>>() {
                show.select(idx);
                (show.orchestra.mode, show.orchestra.overlay) = (mode, overlay);
                for turn in 0..calibrations.len() {
                    for i in 0..3 {
                        show.laser_setup(i).calibration = calibrations[(turn + i * 5) % calibrations.len()];
                    }
                    for _ in 0..8 {
                        step += 1;
                        let what = format!("{} as {mode:?}, calibration {turn}", show.effect_name());
                        lit += tick(&mut show, step, &mut last, &what);
                    }
                }
            }
            assert!(lit > 0, "{mode:?} never showed anything");
        }
    });
}

fn every_attack_and_calibration(mode: Mode) {
    in_time("hostile animations on several lasers", move || {
        let mut show = three_lasers();
        show.effects = attacks().into_iter().map(|h| Box::new(h) as Box<dyn Effect>).collect();
        let (mut last, mut step) = (Last::default(), 0);
        let calibrations = calibrations();
        for overlay in [false, true] {
            (show.orchestra.mode, show.orchestra.overlay) = (mode, overlay);
            let mut lit = 0;
            for idx in 0..show.effects.len() {
                show.select(idx);
                for turn in 0..calibrations.len() * 2 {
                    // Every other time as it is, so the picture itself gets through.
                    for i in 0..3 {
                        show.laser_setup(i).calibration = if turn % 2 == 0 { Calibration::default() } else { calibrations[(turn / 2 + i * 5) % calibrations.len()] };
                    }
                    step += 1;
                    let what = format!("{} as {mode:?}", show.effect_name());
                    lit += tick(&mut show, step, &mut last, &what);
                }
            }
            assert!(lit > 0, "{mode:?}: what lies inside the zones still shows");
        }
    });
}

#[test]
fn wild_places_and_orchestras_do_not_open_any_zone() {
    in_time("wild places", || {
        let mut show = three_lasers();
        let (mut last, mut step) = (Last::default(), 0);
        for (mode, overlay) in ways_to_play() {
            for wild in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, 0.0] {
                for idx in 0..3 {
                    (show.orchestra.mode, show.orchestra.overlay) = (mode, overlay);
                    show.orchestra.wave_beats = wild;
                    show.orchestra.wide_height = wild;
                    show.laser_setup(idx).place = wild;
                    show.laser_setup((idx + 1) % 3).on = step % 40 < 20;
                    show.calibrating = idx == 2;
                    for _ in 0..10 {
                        step += 1;
                        tick(&mut show, step, &mut last, &format!("{mode:?} at {wild}"));
                    }
                }
            }
        }
    });
}

#[test]
fn one_blackout_darkens_every_laser_at_once() {
    let mut show = three_lasers();
    aim_at_the_zones(&mut show);
    // A heavy picture, so some lasers are in the middle of a held one.
    show.select(show.effect_index("Spektrum-Gitter").unwrap());
    let (mut last, mut step) = (Last::default(), 0);
    for (mode, overlay) in ways_to_play() {
        for calibrating in [false, true] {
            (show.orchestra.mode, show.orchestra.overlay) = (mode, overlay);
            show.calibrating = calibrating;
            // At every point of a held picture.
            for ticks in 1..8 {
                show.safety_config().blackout = false;
                // Long enough for every laser to have its turn once.
                let lit: usize = (0..ticks + 90)
                    .map(|_| {
                        step += 1;
                        tick(&mut show, step, &mut last, "before the blackout")
                    })
                    .sum();
                assert!(lit > 0, "{mode:?}, calibrating: {calibrating}");
                show.safety_config().blackout = true;
                for _ in 0..3 {
                    step += 1;
                    assert_eq!(tick(&mut show, step, &mut last, "blackout"), 0);
                    for laser in show.lasers() {
                        assert_eq!(laser.picture().report().status, SafetyStatus::Blackout);
                        assert!(laser.picture().points().iter().all(|p| !p.is_lit()));
                    }
                }
            }
        }
    }
}

#[test]
fn the_brightness_limit_holds_for_every_laser() {
    let mut show = three_lasers();
    aim_at_the_zones(&mut show);
    show.safety_config().max_brightness = 0.25;
    show.calibrating = true;
    show.frame(0.0, &music(0));
    for laser in show.lasers() {
        assert!(laser.picture().points().iter().any(|p| p.is_lit()));
        assert!(laser.picture().points().iter().all(|p| p.color.r.max(p.color.g).max(p.color.b) <= 0.25));
    }
}

/// The first laser's zone is approved; a laser added in the app is not, and
/// stays on the screen until a human has set a zone for it.
#[test]
fn one_lasers_approval_does_not_count_for_another() {
    let approved = SafetyStage::with_dead(SafetyConfig::default(), WALL, &[], Some(DEVICE));
    let mut show = ShowEngine::with_safety(FRAME_RATE, approved);
    assert!(show.add_laser(LaserSetup::new("Laser 2", Size::Large, 1.0)));
    show.restore_lasers(&[LaserSetup::new("a", Size::Large, 0.0), LaserSetup::new("b", Size::Large, 1.0)]);
    for step in 0..30 {
        show.frame(step as f32 / FRAME_RATE as f32, &music(step));
        let [first, second] = show.lasers() else { panic!("two lasers") };
        assert!(first.safety().zone_approved() && first.picture().laser_points(&DEVICE).is_some());
        assert!(!second.safety().zone_approved() && second.picture().laser_points(&DEVICE).is_none());
        assert!(first.picture().laser_points(&DeviceId([1; 6])).is_none());
    }
    // The laser with the approved zone cannot be swapped for another one.
    show.remove_laser(0);
    assert_eq!(show.lasers().len(), 2);
    show.remove_laser(1);
    assert!(show.lasers().len() == 1 && show.safety().zone() == WALL);
}

/// Lyrics from a file nobody has checked, at places in the song that do not
/// exist: huge words, nonsense for times, far too much of everything.
#[test]
fn hostile_lyrics_do_not_open_the_zone() {
    use crate::lyrics::{Card, Lyrics, Sung, Word};
    in_time("hostile lyrics", || {
        let mut show = show_in_wall();
        show.set_text("LASER", VectorFont::default_font(&system_fonts()));
        show.select(show.effect_index("Songtext").unwrap());
        let mut all: Vec<Lyrics> = [
            "[00:00.00]MMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMM".to_string(),
            "[00:00.00]%&$€%&$€@ i\n[00:00.01]W\n[00:00.02]\u{0}\u{202e}a\u{fdfd}\u{1f600}".to_string(),
            "[offset:-60000][00:00.00]<99:99.99>a <00:00.00>b <00:00.00>c".to_string(),
            format!("[00:00.00]{}", "§ß8".repeat(200_000)),
            "[00:00.00][00:00.10][00:00.20]la LA la\n".repeat(50_000),
        ]
        .iter()
        .map(|text| Lyrics::parse(text))
        .collect();
        // Answers from the internet: huge, broken, full of control characters.
        let synced = |lyrics: &str| format!("{{\"syncedLyrics\":\"{lyrics}\"}}").into_bytes();
        let controls: String = (0..32).map(|c| format!("[00:00.00]\\u{c:04x}M\\u202eM\\n")).collect();
        for body in [synced(&"[00:00.00]MW\\n".repeat(60_000)), synced(&controls), synced(&"[00:00.00]W".repeat(200_000)), synced("[00:00.00]M")[..20].to_vec(), vec![0xff; 500], "[".repeat(500_000).into_bytes()] {
            let reply = crate::lrclib::Reply { status: 200, retry_after: None, body };
            all.extend(crate::lrclib::read_reply(&reply).ok().flatten());
        }
        assert_eq!(all.len(), 7, "two of the answers can be read");
        // Past the reader: words and times no file could bring in.
        for wild in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN] {
            for text in ["", "W", &"\u{fdfd}M8".repeat(300)] {
                let word = Word { text: text.to_string(), start: wild };
                all.push(Lyrics { cards: vec![Card { line: usize::MAX, words: vec![word; 9], start: 0.0, end: wild }], ..Default::default() });
                all.push(Lyrics { cards: vec![Card { line: 0, words: vec![], start: wild, end: wild }], ..Default::default() });
            }
        }
        let (mut last, mut step, mut lit) = (None, 0, 0);
        for lyrics in all.into_iter().map(std::sync::Arc::new) {
            for at in [0.0, 0.015, 1.0, -1.0, 60.1, 1e30, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                show.text.song = Some(Sung { lyrics: lyrics.clone(), at: Some(at) });
                for knob in [0.0, 1.0, f32::NAN] {
                    show.params = Params([knob; 8]);
                    for _ in 0..3 {
                        step += 1;
                        let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
                        assert_inside(&WALL, &frame, &mut last, "hostile lyrics");
                        assert!(frame.points().len() <= 1500, "too many points");
                        lit += frame.report().lit_points;
                    }
                }
            }
        }
        assert!(lit > 0, "what lies inside the zone still shows");
    });
}
