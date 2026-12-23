//! Rule number one, tested through the whole pipeline: whatever the effects
//! draw, with whatever settings, nothing leaves the zone.
//!
//! These tests take every effect from `all_effects()`, so a new effect is
//! covered the moment it is registered. This is a safety file like
//! `safety.rs` (see AGENTS.md).

use std::path::Path;

use crate::analysis::AudioFeatures;
use crate::effects::{Look, Params};
use crate::font::{VectorFont, system_fonts};
use crate::laser::{Point, Rgb};
use crate::lasers::{LaserSetup, Size};
use crate::safety::tests::{BadLine, DEVICE, Mirrors, assert_inside, request, temp_folder};
use crate::safety::{DeviceId, LaserId, SafetyConfig, SafetyStage, SafetyStatus, Zone, ZoneBlocker, ZoneRequest};
use crate::show::{FRAME_RATE, ShowEngine};
use crate::svg::Artwork;

/// From wide open to one small wall, also off-centre and thin.
const ZONES: [(&str, Zone); 5] = [
    ("full", Zone { x0: -1.0, y0: -1.0, x1: 1.0, y1: 1.0 }),
    ("standard", Zone::STANDARD),
    ("one wall", Zone { x0: -0.3, y0: 0.1, x1: 0.4, y1: 0.6 }),
    ("corner", Zone { x0: 0.55, y0: -1.0, x1: 1.0, y1: -0.6 }),
    ("strip", Zone { x0: -1.0, y0: -0.06, x1: 1.0, y1: 0.06 }),
];

/// A small random number generator, the same on every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// 0..1
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// A show with text and artwork, so every effect has something to draw.
fn show_in(zone: Zone) -> ShowEngine {
    let safety = SafetyStage::with_zone(SafetyConfig { max_brightness: 1.0, ..Default::default() }, zone);
    let mut show = ShowEngine::with_safety(FRAME_RATE, safety);
    show.set_text("LASER SHOW\nJETZT", VectorFont::default_font(&system_fonts()));
    show.set_art(Artwork::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/svg/hampelmann"), 12.0).unwrap());
    show
}

fn music(step: u64) -> AudioFeatures {
    AudioFeatures { beat_count: step / 30, beat_phase: (step % 30) as f32 / 30.0, bar_beat: (step / 30 % 4) as u32, bpm: 120.0, ..AudioFeatures::busy() }
}

#[test]
fn every_effect_stays_inside_every_zone() {
    let mut dice = Dice(0x5eed_1a5e);
    let mut knob_sets = vec![[0.0; 8], [0.5; 8], [1.0; 8], Params::default().0];
    for _ in 0..3 {
        knob_sets.push(std::array::from_fn(|_| dice.unit()));
    }
    for (zone_name, zone) in ZONES {
        let mut show = show_in(zone);
        let mut last = None;
        let mut step = 0;
        for idx in 0..show.effects.len() {
            if !show.is_ready(idx) {
                // Only the text effects may sit out, on a machine without fonts.
                assert!(show.text.lines.is_empty(), "{} has nothing to show", show.effects[idx].name());
                continue;
            }
            show.select(idx);
            let name = show.effect_name();
            let mut lit = 0;
            for knobs in &knob_sets {
                show.params = Params(*knobs);
                for _ in 0..90 {
                    step += 1;
                    let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
                    assert_inside(&zone, &frame, &mut last, &format!("{name} in zone {zone_name:?}"));
                    lit += frame.report().lit_points;
                }
            }
            // Guards against a test that passes because nothing is drawn.
            if zone_name == "full" {
                assert!(lit > 0, "{name} never showed anything");
            }
        }
    }
}

#[test]
fn a_whole_show_stays_inside_the_zone() {
    let (_, zone) = ZONES[2];
    for look in [Look::Colorful, Look::Matrix] {
        let mut show = show_in(zone);
        show.look = look;
        show.auto_mode = true;
        show.params.0[7] = 0.0; // change effect as often as possible
        let mut dice = Dice(0xbead_cafe);
        let (mut last, mut seen) = (None, std::collections::HashSet::new());
        for step in 0..6000u64 {
            // Someone turning the knobs all the time.
            if step % 45 == 0 {
                let knob = (dice.next() % 7) as usize;
                show.params.0[knob] = dice.unit();
            }
            let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
            assert_inside(&zone, &frame, &mut last, show.effect_name());
            seen.insert(show.effect_name());
        }
        assert!(seen.len() > 5, "the show went through several effects, not {seen:?}");
    }
}

#[test]
fn blackout_and_a_held_picture_stay_inside_the_zone() {
    let (_, zone) = ZONES[2];
    let mut show = show_in(zone);
    show.select(show.effect_index("Spektrum-Gitter").unwrap());
    let mut last = None;
    for step in 0..600u64 {
        show.safety_config().blackout = step % 100 > 60;
        let frame = show.frame(step as f32 / FRAME_RATE as f32, &music(step));
        assert_inside(&zone, &frame, &mut last, "blackout");
        if step % 100 > 60 {
            assert_eq!(frame.report().status, SafetyStatus::Blackout);
            assert!(frame.points().iter().all(|p| !p.is_lit()));
        }
    }
}

/// Dead areas in the middle, across the whole picture, and overlapping ones.
const DEAD: [&[Zone]; 3] = [
    &[Zone { x0: -0.15, y0: -0.1, x1: 0.2, y1: 0.15 }],
    &[Zone { x0: -1.0, y0: -0.45, x1: 1.0, y1: -0.35 }, Zone { x0: 0.4, y0: -1.0, x1: 0.42, y1: 1.0 }],
    &[Zone { x0: -0.6, y0: 0.0, x1: 0.1, y1: 0.5 }, Zone { x0: -0.1, y0: 0.3, x1: 0.5, y1: 0.9 }, Zone { x0: 0.0, y0: -0.8, x1: 0.03, y1: -0.7 }],
];

/// Three lasers, each with dead areas of its own, on a line that repeats
/// frames, loses some and breaks off. Slow mirrors behind it.
#[test]
fn no_effect_lights_a_dead_area_even_with_slow_mirrors() {
    let mut dice = Dice(0x51de_1a5e);
    let mut show = show_in(Zone::STANDARD);
    let stage = |dead| SafetyStage::with_dead(SafetyConfig { max_brightness: 1.0, ..Default::default() }, ZONES[0].1, dead, None);
    let (text, art) = (std::mem::take(&mut show.text), std::mem::take(&mut show.art));
    let mut show = ShowEngine::with_safety(FRAME_RATE, stage(DEAD[0]));
    (show.text, show.art) = (text, art);
    for dead in &DEAD[1..] {
        assert!(show.add_laser_with(LaserSetup::new("Test", Size::Large, 1.0), stage(dead)));
    }
    let mut mirrors = [Mirrors::new(), Mirrors::new(), Mirrors::new()];
    let mut lines = [BadLine(1), BadLine(2), BadLine(3)];
    let mut step = 0;
    for idx in (0..show.effects.len()).filter(|&i| show.is_ready(i)).collect::<Vec<_>>() {
        show.select(idx);
        let before: Vec<usize> = mirrors.iter().map(|m| m.lit).collect();
        for knobs in [Params::default().0, [1.0; 8], std::array::from_fn(|_| dice.unit())] {
            show.params = Params(knobs);
            for _ in 0..60 {
                step += 1;
                show.frame(step as f32 / FRAME_RATE as f32, &music(step));
                for (i, laser) in show.lasers().iter().enumerate().filter(|(_, l)| l.fresh()) {
                    assert_eq!(laser.safety().dead(), DEAD[i]);
                    assert!(laser.picture().points().len() <= 1500);
                    lines[i].send(laser.picture(), &mut mirrors[i], DEAD[i], show.effect_name());
                }
            }
        }
        let lit: usize = mirrors.iter().zip(before).map(|(m, b)| m.lit - b).sum();
        assert!(lit > 0, "{}: nothing is left of it", show.effect_name());
    }
}

#[test]
fn only_the_approved_device_gets_points_through_the_whole_show() {
    let folder = temp_folder("show-device");
    let id = LaserId::first();
    let other = DeviceId([9; 6]);
    let mut show = stored_show(&folder, std::slice::from_ref(&id));
    assert!(show.set_device(0, Some(DEVICE)));
    let asked = ZoneRequest { device: Some(DEVICE), dead: DEAD[0].to_vec(), ..request(&id, Zone::STANDARD) };
    show.change_zone(0, &asked).unwrap();
    let gets = |show: &mut ShowEngine| {
        show.safety_config().blackout = false;
        show.frame(0.0, &music(1));
        [DEVICE, other].map(|d| show.lasers()[0].picture().laser_points(&d).is_some())
    };
    assert_eq!(gets(&mut show), [true, false]);
    // Another device: at once nothing for either of them, not even for the
    // picture that was there.
    show.set_device(0, Some(other));
    assert!([DEVICE, other].iter().all(|d| show.lasers()[0].picture().laser_points(d).is_none()));
    assert_eq!(gets(&mut show), [false, false]);
    std::fs::remove_dir_all(folder).unwrap();
}

/// A show like the app starts it: every laser with the zone stored for it.
fn stored_show(folder: &Path, ids: &[LaserId]) -> ShowEngine {
    let load = |id: &LaserId| SafetyStage::load(SafetyConfig::default(), id.clone(), None, folder);
    let mut show = ShowEngine::with_safety(FRAME_RATE, load(&ids[0]));
    for id in &ids[1..] {
        assert!(show.add_laser_with(LaserSetup::new("Test", Size::Large, 1.0), load(id)));
    }
    show.select(show.effect_index("Spektrum-Gitter").unwrap());
    show
}

/// Plays a while, checks every laser against `zones`, and returns how many
/// lit points each laser drew.
fn play(show: &mut ShowEngine, zones: &[Zone]) -> Vec<usize> {
    let mut last = vec![None; zones.len()];
    let mut lit = vec![0; zones.len()];
    for step in 0..240u64 {
        show.frame(step as f32 / FRAME_RATE as f32, &music(step));
        for (i, laser) in show.lasers().iter().enumerate() {
            assert_inside(&zones[i], laser.picture(), &mut last[i], &format!("laser {}", i + 1));
            lit[i] += laser.picture().report().lit_points;
        }
    }
    lit
}

#[test]
fn every_laser_stays_inside_the_zone_approved_for_it() {
    let folder = temp_folder("show-zones");
    let ids = [LaserId::first(), LaserId::fresh(), LaserId::fresh()];
    let zones = [Zone { x0: -0.9, y0: -0.9, x1: 0.1, y1: 0.9 }, Zone { x0: -0.2, y0: -0.8, x1: 0.9, y1: 0.3 }, Zone::STANDARD];
    let mut show = stored_show(&folder, &ids);
    show.safety_config().blackout = true;
    for i in 0..2 {
        // Asked about one laser, handed to another: nobody takes it.
        assert_eq!(show.change_zone(2, &request(&ids[i], zones[i])), Err(vec![ZoneBlocker::WrongLaser]));
        assert_eq!(show.change_zone(i, &request(&ids[i], zones[i])), Ok(()));
    }
    // The third one has none, and gets nothing from the approvals of the
    // others: neither now nor after a restart.
    show.safety_config().blackout = false;
    for mut show in [show, stored_show(&folder, &ids)] {
        assert!(play(&mut show, &zones).iter().all(|&lit| lit > 0));
        for (i, laser) in show.lasers().iter().enumerate() {
            assert_eq!(laser.safety().zone(), zones[i]);
            assert_eq!(laser.safety().zone_approved(), i < 2, "laser {}", i + 1);
        }
    }

    // In another order the zones stay with their lasers.
    let mut swapped = stored_show(&folder, &[ids[1].clone(), ids[2].clone(), ids[0].clone()]);
    play(&mut swapped, &[zones[1], zones[2], zones[0]]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_removed_lasers_zone_never_comes_back_with_another_laser() {
    let folder = temp_folder("show-removed");
    let ids = [LaserId::first(), LaserId::fresh()];
    let mut show = stored_show(&folder, &ids);
    show.safety_config().blackout = true;
    show.change_zone(1, &request(&ids[1], ZONES[2].1)).unwrap();
    // Two lasers with one id, and so with one zone, are not possible.
    let same = SafetyStage::load(SafetyConfig::default(), ids[1].clone(), None, &folder);
    assert!(!show.add_laser_with(LaserSetup::new("Zwilling", Size::Large, 2.0), same));

    show.remove_laser(1);
    let new = SafetyStage::load(SafetyConfig::default(), LaserId::fresh(), None, &folder);
    assert!(show.add_laser_with(LaserSetup::new("Test", Size::Large, 1.0), new));
    assert!(!show.lasers()[1].safety().zone_approved());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn one_damaged_zone_keeps_every_laser_dark() {
    let folder = temp_folder("show-damaged");
    let ids = [LaserId::first(), LaserId::fresh(), LaserId::fresh()];
    for damaged in 0..3 {
        let file = folder.join(format!("zone-{}.txt", ids[damaged].text()));
        std::fs::write(&file, "x0=-1").unwrap();
        let mut show = stored_show(&folder, &ids);
        assert_eq!(show.broken_zones().collect::<Vec<_>>(), [damaged]);
        assert_eq!(play(&mut show, &[Zone::STANDARD; 3]), [0, 0, 0], "damaged: {damaged}");
        assert_eq!(show.lasers()[damaged].picture().report().status, SafetyStatus::ZoneBroken);

        // A human sets it again, and only then there is light.
        show.safety_config().blackout = true;
        show.change_zone(damaged, &request(&ids[damaged], Zone::STANDARD)).unwrap();
        show.safety_config().blackout = false;
        assert!(play(&mut show, &[Zone::STANDARD; 3]).iter().all(|&lit| lit > 0));
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_dir_all(folder).unwrap();
}

/// Not through the effects at all: any points, also absurd ones.
#[test]
fn random_points_never_leave_a_random_zone() {
    let mut dice = Dice(0x0dd_ba11);
    let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN, 0.0, -0.0];
    let (mut frames_with_light, mut blanked) = (0, 0);
    for _ in 0..200 {
        let (cx, cy) = (dice.unit() * 1.6 - 0.8, dice.unit() * 1.6 - 0.8);
        let (w, h) = (0.06 + dice.unit(), 0.06 + dice.unit());
        let zone = Zone { x0: (cx - w).max(-1.0), y0: (cy - h).max(-1.0), x1: (cx + w).min(1.0), y1: (cy + h).min(1.0) };
        zone.check().unwrap();
        let mut stage = SafetyStage::with_zone(SafetyConfig { max_brightness: dice.unit() * 1.5, ..Default::default() }, zone);
        let mut last = None;
        for _ in 0..12 {
            let count = (dice.next() % 700) as usize;
            let mut number = |spread: f32| if dice.next() % 40 == 0 { odd[(dice.next() % 7) as usize] } else { (dice.unit() * 2.0 - 1.0) * spread };
            let points: Vec<Point> = (0..count).map(|_| Point::lit(number(1.5), number(1.5), Rgb { r: number(2.0), g: number(2.0), b: number(2.0) })).collect();
            let frame = stage.apply(points);
            assert_inside(&zone, &frame, &mut last, "random points");
            assert!(frame.points().iter().all(|p| p.color.r.max(p.color.g).max(p.color.b) <= stage.config.max_brightness.clamp(0.0, 1.0)));
            frames_with_light += usize::from(frame.report().lit_points > 0);
            blanked += frame.report().zone_blanked;
        }
    }
    // Both happened: light came through, and light was stopped.
    assert!(frames_with_light > 100 && blanked > 10_000, "{frames_with_light} frames with light, {blanked} points stopped");
}
