//! The greeting shown when the app starts: a Christmas tree of light grows
//! as a spiral, gets its star and its baubles, and the beam writes a wish
//! below it. It has a show engine of its own with a zone nobody has
//! approved, so it is a picture on the screen and never reaches a laser.

use std::f32::consts::TAU;

use crate::analysis::AudioFeatures;
use crate::effects::{Effect, EffectCtx};
use crate::font::VectorFont;
use crate::laser::{Rgb, Stroke};
use crate::safety::SafeFrame;
use crate::show::ShowEngine;
use crate::title::{length, smooth, stretch, swing};

pub const WISH: &str = "HAPPY CHRISTMAS";
/// Length of the greeting in seconds.
pub const SECONDS: f32 = 12.0;

/// When things happen, in seconds.
const TREE_DONE: f32 = 3.2;
const STAR_IN: f32 = 3.0;
const BAUBLES_IN: f32 = 3.6;
const WISH_IN: f32 = 4.6;
const WISH_DONE: f32 = 8.4;
const FADE: f32 = 10.8;

const GREEN: f32 = 0.36;
const GOLD: f32 = 0.13;
const ICE: f32 = 0.52;

/// The tree: a spiral around a cone, from the tip down.
const TIP: f32 = 0.62;
const FOOT: f32 = -0.3;
const TURNS: f32 = 6.0;

/// A point on the tree's spiral, `u` from the tip (0) to the foot (1),
/// seen slightly from above, with the tree turned by `turn`.
fn on_tree(u: f32, turn: f32) -> (f32, f32) {
    let r = 0.46 * u;
    let a = u * TURNS * TAU + turn;
    (r * a.cos(), TIP + (FOOT - TIP) * u + 0.24 * r * a.sin())
}

pub struct Greeting;

impl Effect for Greeting {
    fn name(&self) -> &'static str {
        "Weihnachtsgruß"
    }
    /// `ctx.time` counts from the start of the greeting.
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let t = ctx.time;
        let light = 1.0 - smooth((t - FADE) / (SECONDS - FADE));
        let color = |hue: f32, k: f32| Rgb::from_hue(hue).scaled(k.clamp(0.0, 1.0) * light);
        let mut strokes = Vec::new();

        // Snow: six arms drawn in one line, falling all the way through.
        for i in 0..5 {
            let k = i as f32;
            let way = (t * (0.09 + 0.012 * k) + k * 0.37).fract();
            let (x, y) = (-0.72 + 0.36 * k + 0.05 * (t * 0.8 + k * 2.0).sin(), 0.8 - 1.2 * way);
            // Beside the tree, not through it.
            let x = if x.abs() < 0.5 { 0.6 * if i % 2 == 0 { -1.0 } else { 1.0 } + 0.4 * x } else { x };
            let mut pts = vec![(x, y)];
            for arm in 0..6 {
                let a = arm as f32 / 6.0 * TAU + t * 0.5 + k;
                pts.push((x + 0.035 * a.cos(), y + 0.035 * a.sin()));
                pts.push((x, y));
            }
            strokes.push(Stroke::open(pts, color(ICE, 0.7 * smooth(t) * (4.0 * way.min(1.0 - way)).min(1.0))));
        }

        // The tree, drawn from the tip down.
        let turn = t * 0.9;
        let grown = smooth(t / TREE_DONE);
        let steps = (TURNS * 18.0) as usize;
        let spiral: Vec<_> = (0..=steps).map(|i| i as f32 / steps as f32).filter(|&u| u <= grown).map(|u| on_tree(u, turn)).collect();
        if spiral.len() > 8 {
            strokes.push(Stroke::open(spiral, color(GREEN, 1.0)));
        }
        let trunk = smooth((t - TREE_DONE) * 2.0);
        if trunk > 0.0 {
            let y = FOOT - 0.06;
            strokes.push(Stroke::open(vec![(-0.05, y), (-0.05, y - 0.12 * trunk), (0.05, y - 0.12 * trunk), (0.05, y)], color(0.07, 0.8)));
        }

        // The star on top, turning about its upright axis.
        let star = swing((t - STAR_IN) / 0.7);
        if t > STAR_IN {
            let r = 0.11 * star * (1.0 + 0.12 * (t * 5.0).sin());
            // Never quite edge-on, so it always looks like a star.
            let flat = 0.45 + 0.55 * (t * 1.6).cos().abs();
            let pts = (0..10)
                .map(|i| {
                    let a = TAU * (0.25 + i as f32 / 10.0);
                    let r = if i % 2 == 0 { r } else { r * 0.42 };
                    (r * a.cos() * flat, TIP + 0.09 + r * a.sin())
                })
                .collect();
            strokes.push(Stroke::closed(pts, color(GOLD, 1.0)));
        }

        // Baubles hanging on the spiral, coming on one by one, twinkling.
        for i in 0..7 {
            let k = i as f32;
            let on = swing((t - BAUBLES_IN - k * 0.16) / 0.5);
            if t < BAUBLES_IN + k * 0.16 {
                continue;
            }
            let (x, y) = on_tree(0.3 + 0.67 * k / 6.0, turn);
            let r = 0.028 * on;
            let twinkle = 0.65 + 0.35 * (t * 6.0 + k * 1.7).sin();
            let hue = [0.0, GOLD, 0.62, 0.9][i % 4];
            strokes.push(Stroke::closed((0..6).map(|j| j as f32 / 6.0 * TAU).map(|a| (x + r * a.cos(), y - r + r * a.sin())).collect(), color(hue, twinkle)));
        }

        // The wish, written letter by letter, from red to gold.
        if let Some(line) = ctx.text.lines.first()
            && t > WISH_IN
        {
            let scale = 1.62 / line.width.max(1e-3) * (1.0 + 0.02 * (t * TAU / 1.2).sin() * smooth(t - WISH_DONE));
            let count = line.glyphs.len().max(1) as f32;
            for (i, glyph) in line.glyphs.iter().enumerate() {
                let u = i as f32 / count;
                let start = WISH_IN + (WISH_DONE - WISH_IN - 0.8) * u;
                let written = smooth((t - start) / 0.8);
                let contours = &line.contours[glyph.clone()];
                let mut left = written * contours.iter().map(|c| length(c)).sum::<f32>();
                for c in contours {
                    let part = stretch(c, 0.0, left);
                    left -= length(c);
                    if part.len() > 1 {
                        let place = |(x, y): (f32, f32)| ((x - line.width / 2.0) * scale, -0.7 + (y - line.cap_height / 2.0) * scale);
                        strokes.push(Stroke::open(part.into_iter().map(place).collect(), color(GOLD * u, 1.0)));
                    }
                }
            }
        }
        strokes
    }
}

/// The greeting, ready to play.
pub struct Splash {
    show: ShowEngine,
}

impl Splash {
    pub fn new(font: Option<VectorFont>) -> Self {
        let mut show = ShowEngine::default();
        show.effects = vec![Box::new(Greeting)];
        show.select(0);
        show.set_text(WISH, font);
        Self { show }
    }

    /// The picture at `time` seconds; None once the greeting is over.
    pub fn frame(&mut self, time: f32) -> Option<SafeFrame> {
        (time < SECONDS).then(|| self.show.frame(time, &AudioFeatures::default()))
    }

    pub fn refresh_hz(&self) -> f32 {
        self.show.refresh_hz()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::system_fonts;
    use crate::safety::{SafetyStatus, Zone};

    #[test]
    fn the_greeting_plays_through_inside_the_zone_and_ends() {
        let mut splash = Splash::new(VectorFont::default_font(&system_fonts()));
        let (mut most, mut step) = (0, 0);
        while let Some(frame) = splash.frame(step as f32 / 60.0) {
            assert_eq!(frame.report().status, SafetyStatus::Ok, "step {step}");
            assert_eq!(frame.report().zone_blanked, 0, "step {step}: drawn past the edge");
            assert!(frame.points().iter().all(|p| Zone::STANDARD.contains(p.x, p.y)));
            assert!(frame.points().len() < 1500, "step {step}: the picture would be cut");
            assert!(frame.laser_points(&crate::safety::tests::DEVICE).is_none(), "a greeting for the screen, never for a laser");
            most = most.max(frame.report().lit_points);
            step += 1;
        }
        assert_eq!(step, (SECONDS * 60.0) as u32);
        assert!(most > 300);
    }

    #[test]
    fn it_works_without_any_font() {
        let mut splash = Splash::new(None);
        assert!(splash.frame(8.0).unwrap().report().lit_points > 100);
    }
}
