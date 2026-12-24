//! Generative effects. Each one turns the current music state and the user's
//! parameters into vector strokes; the scanner and safety stages do the rest.

use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};

use crate::analysis::{AudioFeatures, SPECTRUM_BANDS, WAVE_POINTS};
use crate::font::TextLayouts;
use crate::laser::{Rgb, Stroke};
use crate::matrix::{BitStream, BulletTime, CodeRain, GridFlight, Terminal};
use crate::egg::FriedEgg;
use crate::flight::ValleyFlight;
use crate::neon::LightTrails;
use crate::songtext::SongText;
use crate::svg::Artwork;
use crate::title::TitleCard;
use crate::trench::TrenchRun;

/// The eight live parameters, 0..1 each. MIDI knobs map onto these.
#[derive(Clone, Copy, Debug)]
pub struct Params(pub [f32; 8]);

impl Params {
    pub const NAMES: [&'static str; 8] =
        ["Größe", "Tempo", "Farbe", "Komplexität", "Beat-Reaktion", "Drehung", "Helligkeit", "Wechsel alle … Takte"];

    /// Every value within 0..1, whatever was put in; no-numbers become the
    /// default. The effects count on it.
    pub fn sound(&self) -> Self {
        let standard = Self::default();
        Self(std::array::from_fn(|i| if self.0[i].is_nan() { standard.0[i] } else { self.0[i].clamp(0.0, 1.0) }))
    }

    pub fn size(&self) -> f32 {
        0.2 + 0.7 * self.0[0]
    }
    pub fn speed(&self) -> f32 {
        0.1 + 2.0 * self.0[1]
    }
    pub fn hue(&self) -> f32 {
        self.0[2]
    }
    pub fn complexity(&self) -> f32 {
        self.0[3]
    }
    pub fn reaction(&self) -> f32 {
        self.0[4]
    }
    pub fn rotation(&self) -> f32 {
        self.0[5] * 2.0 - 1.0
    }
    pub fn brightness(&self) -> f32 {
        self.0[6]
    }
    /// How many bars the auto mode stays on one effect: 2, 4, 8 or 16.
    pub fn bars_per_change(&self) -> u64 {
        [2, 4, 8, 16][((self.0[7] * 3.99) as usize).min(3)]
    }
}

impl Default for Params {
    fn default() -> Self {
        Self([0.6, 0.35, 0.3, 0.4, 0.7, 0.6, 0.8, 0.4])
    }
}

/// The show's colour scheme.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Look {
    /// The hue knob and the auto mode pick the colours.
    #[default]
    Colorful,
    /// Everything in the green of old phosphor screens.
    Matrix,
}

pub struct EffectCtx<'a> {
    /// Wall-clock seconds since start; effects animate on this.
    pub time: f32,
    pub audio: &'a AudioFeatures,
    pub params: &'a Params,
    /// 1 right on a beat, falling to 0 before the next one.
    pub beat_pulse: f32,
    /// Like `beat_pulse`, but only on the bar's first beat.
    pub bar_pulse: f32,
    /// Hue that the auto mode shifts over time, added to the user's hue.
    pub hue_shift: f32,
    /// The text the text effect shows, already laid out.
    pub text: &'a TextLayouts,
    /// Imported artwork (SVG) for the graphic effect.
    pub art: &'a Artwork,
    pub look: Look,
}

impl EffectCtx<'_> {
    pub fn color(&self, offset: f32) -> Rgb {
        self.steady_color(self.hue_shift + offset)
    }
    /// Like `color`, but without the auto mode's colour changes: the hue
    /// knob alone decides.
    pub fn steady_color(&self, offset: f32) -> Rgb {
        match self.look {
            Look::Colorful => Rgb::from_hue(self.params.hue() + offset).scaled(self.params.brightness()),
            // Where other looks change the hue, this one varies the green.
            Look::Matrix => self.code_color(0.45 * (1.0 - ((offset * 4.0).rem_euclid(2.0) - 1.0).abs())),
        }
    }
    /// Phosphor green for the code effects, in every look. `glow` runs from
    /// 0 (deep green) to 1 (nearly white, for the leading glyph of a column).
    pub fn code_color(&self, glow: f32) -> Rgb {
        let g = glow.clamp(0.0, 1.0);
        Rgb::new(0.8 * g * g, 1.0, 0.12 + 0.7 * g).scaled(self.params.brightness())
    }
    /// Beat pulse scaled by the user's reaction setting.
    pub fn kick(&self) -> f32 {
        self.beat_pulse * self.params.reaction()
    }
}

pub trait Effect {
    fn name(&self) -> &'static str;
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke>;
    /// False if the effect has nothing to show (the text effect without
    /// text, the graphic effect without artwork).
    fn is_ready(&self, _text: &TextLayouts, _art: &Artwork) -> bool {
        true
    }
    /// False if the auto mode should leave it out for now.
    fn suits_auto(&self, text: &TextLayouts, art: &Artwork) -> bool {
        self.is_ready(text, art)
    }
}

pub fn all_effects() -> Vec<Box<dyn Effect>> {
    vec![
        Box::new(PulseRings::default()),
        Box::new(Lissajous::default()),
        Box::new(Tunnel::default()),
        Box::new(BeamFan::default()),
        Box::new(SpectrumWave),
        Box::new(Spirograph::default()),
        Box::new(Rose::default()),
        Box::new(Solids::default()),
        Box::new(Heart),
        Box::new(Star::default()),
        Box::new(CircleWave::default()),
        Box::new(WarpEchoes::default()),
        Box::new(SpectrumGrid::default()),
        Box::new(CodeRain::default()),
        Box::new(BitStream::default()),
        Box::new(GridFlight::default()),
        Box::new(BulletTime),
        Box::new(LightTrails::default()),
        Box::new(ValleyFlight::default()),
        Box::new(TrenchRun::default()),
        Box::new(FriedEgg::default()),
        Box::new(TextEffect),
        Box::new(Terminal),
        Box::new(TitleCard::default()),
        Box::new(SongText::default()),
        Box::new(ArtEffect),
    ]
}

/// Rotation that runs continuously and gets a push on every beat.
#[derive(Default)]
struct Spin {
    angle: f32,
    last_time: f32,
}

impl Spin {
    fn advance(&mut self, ctx: &EffectCtx, rate: f32) -> f32 {
        let dt = (ctx.time - self.last_time).clamp(0.0, 0.1);
        self.last_time = ctx.time;
        self.angle += dt * rate * ctx.params.rotation() * ctx.params.speed() * (1.0 + 3.0 * ctx.kick());
        self.angle
    }
}

fn polygon(cx: f32, cy: f32, r: f32, sides: usize, rot: f32) -> Vec<(f32, f32)> {
    (0..sides)
        .map(|i| {
            let a = rot + i as f32 / sides as f32 * TAU;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// Concentric rings that breathe with the kick.
#[derive(Default)]
pub struct PulseRings {
    spin: Spin,
}

impl Effect for PulseRings {
    fn name(&self) -> &'static str {
        "Puls-Ringe"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 1.0);
        let rings = 1 + (ctx.params.complexity() * 3.0) as usize;
        let base = ctx.params.size() * 0.75;
        (0..rings)
            .map(|i| {
                let f = 1.0 - i as f32 / (rings as f32 + 0.5);
                let r = base * f * (0.8 + 0.35 * ctx.kick() + 0.15 * ctx.audio.bass);
                // Outer ring flashes white on the downbeat.
                let mut c = ctx.color(i as f32 * 0.12);
                if i == 0 && ctx.bar_pulse > 0.5 {
                    c = Rgb::new(1.0, 1.0, 1.0).scaled(ctx.params.brightness());
                }
                Stroke::closed(polygon(0.0, 0.0, r, 72, rot + i as f32), c)
            })
            .collect()
    }
}

/// A Lissajous figure; its frequency ratio steps with complexity.
#[derive(Default)]
pub struct Lissajous {
    spin: Spin,
    phase: f32,
}

impl Effect for Lissajous {
    fn name(&self) -> &'static str {
        "Lissajous"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 0.6);
        self.phase = rot * 0.7;
        let ratios = [(1.0, 2.0), (2.0, 3.0), (3.0, 4.0), (3.0, 5.0), (5.0, 4.0)];
        let (a, b) = ratios[((ctx.params.complexity() * 4.99) as usize).min(4)];
        let s = ctx.params.size() * (0.75 + 0.25 * ctx.kick() + 0.1 * ctx.audio.mid);
        let n = 240;
        let pts = (0..n)
            .map(|i| {
                let t = i as f32 / n as f32 * TAU;
                (s * (a * t + self.phase).sin(), s * (b * t).sin())
            })
            .collect();
        vec![Stroke::closed(pts, ctx.color(ctx.audio.high * 0.2))]
    }
}

/// Polygons flying outwards, faster on the beat.
#[derive(Default)]
pub struct Tunnel {
    spin: Spin,
    travel: f32,
    last_time: f32,
}

impl Effect for Tunnel {
    fn name(&self) -> &'static str {
        "Tunnel"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 0.4);
        let dt = (ctx.time - self.last_time).clamp(0.0, 0.1);
        self.last_time = ctx.time;
        self.travel += dt * ctx.params.speed() * 0.35 * (1.0 + 4.0 * ctx.kick());
        let sides = 3 + (ctx.params.complexity() * 5.0) as usize;
        let count = 5;
        (0..count)
            .map(|i| {
                let z = (self.travel + i as f32 / count as f32).fract();
                // Small near the centre (far away), big at the edge (close).
                let r = ctx.params.size() * (0.1 + 0.9 * z * z);
                let fade = (z * 3.0).min(1.0);
                Stroke::closed(polygon(0.0, 0.0, r, sides, rot + z * PI * 0.5), ctx.color(z * 0.3).scaled(fade))
            })
            .collect()
    }
}

/// Beams fanning out from near the centre; they reach further on the beat.
#[derive(Default)]
pub struct BeamFan {
    spin: Spin,
}

impl Effect for BeamFan {
    fn name(&self) -> &'static str {
        "Strahlenfächer"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 1.2);
        let beams = 4 + (ctx.params.complexity() * 12.0) as usize;
        // Start away from the centre so the beams don't pile up in one spot.
        let inner = 0.12;
        let outer = ctx.params.size() * (0.55 + 0.45 * ctx.kick().max(ctx.audio.bass * 0.6));
        (0..beams)
            .map(|i| {
                let a = rot + i as f32 / beams as f32 * TAU;
                let (c, s) = (a.cos(), a.sin());
                Stroke::open(vec![(inner * c, inner * s), (outer * c, outer * s)], ctx.color(i as f32 / beams as f32 * 0.25))
            })
            .collect()
    }
}

/// An oscilloscope-like wave whose shape follows bass, mids and highs.
pub struct SpectrumWave;

impl Effect for SpectrumWave {
    fn name(&self) -> &'static str {
        "Spektrum-Welle"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let w = ctx.params.size();
        let n = 160;
        let t = ctx.time * ctx.params.speed() * 3.0;
        let a = &ctx.audio;
        let amp = 0.08 + 0.3 * (a.level + ctx.kick() * 0.5);
        let k = 1.0 + ctx.params.complexity() * 3.0;
        let pts = (0..=n)
            .map(|i| {
                let x = -w + 2.0 * w * i as f32 / n as f32;
                let u = x / w * PI;
                let y = amp
                    * (a.bass * (u * k + t).sin() + 0.6 * a.mid * (u * k * 3.0 - t * 1.7).sin()
                        + 0.3 * a.high * (u * k * 7.0 + t * 2.3).sin()
                        + 0.25 * (u * 2.0 + t * 0.5).sin());
                (x, y)
            })
            .collect();
        vec![Stroke::open(pts, ctx.color(0.0))]
    }
}

/// A spirograph (hypotrochoid). The pen distance follows the bass, so the
/// figure breathes; complexity picks the gear ratio.
#[derive(Default)]
pub struct Spirograph {
    spin: Spin,
}

impl Effect for Spirograph {
    fn name(&self) -> &'static str {
        "Spirograph"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 0.8);
        let gears = [(5.0, 3.0), (7.0, 3.0), (8.0, 3.0), (7.0, 2.0), (9.0, 4.0)];
        let (big, small): (f32, f32) = gears[((ctx.params.complexity() * 4.99) as usize).min(4)];
        let pen = small * (0.7 + 0.4 * ctx.audio.bass);
        let norm = big - small + pen;
        let s = ctx.params.size() * (0.8 + 0.2 * ctx.kick()) / norm;
        let turns = small as usize;
        let n = 90 * turns;
        let (cr, sr) = (rot.cos(), rot.sin());
        let pts = (0..n)
            .map(|i| {
                let t = i as f32 / n as f32 * TAU * turns as f32;
                let k = (big - small) / small;
                let x = (big - small) * t.cos() + pen * (k * t).cos();
                let y = (big - small) * t.sin() - pen * (k * t).sin();
                (s * (x * cr - y * sr), s * (x * sr + y * cr))
            })
            .collect();
        vec![Stroke::closed(pts, ctx.color(0.1 * ctx.audio.mid))]
    }
}

/// A rose curve; its petals swell on the beat.
#[derive(Default)]
pub struct Rose {
    spin: Spin,
}

impl Effect for Rose {
    fn name(&self) -> &'static str {
        "Rose"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 1.0);
        let k = 2 + ((ctx.params.complexity() * 4.99) as usize).min(4);
        // Odd k closes after half a turn, even k needs a full one.
        let span = if k % 2 == 1 { PI } else { TAU };
        let s = ctx.params.size() * (0.7 + 0.25 * ctx.kick());
        let n = 40 * k;
        let pts = (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * span;
                let r = s * (k as f32 * a).cos();
                (r * (a + rot).cos(), r * (a + rot).sin())
            })
            .collect();
        vec![Stroke::closed(pts, ctx.color(0.15 * ctx.audio.high))]
    }
}

/// Wireframe solids turning in 3D: tetrahedron, cube or octahedron.
#[derive(Default)]
pub struct Solids {
    spin: Spin,
}

impl Effect for Solids {
    fn name(&self) -> &'static str {
        "3D-Körper"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        const T: f32 = 0.577_35; // 1/sqrt(3): puts cube corners on the unit sphere
        const TETRA: [[f32; 3]; 4] = [[T, T, T], [T, -T, -T], [-T, T, -T], [-T, -T, T]];
        const CUBE: [[f32; 3]; 8] =
            [[-T, -T, -T], [T, -T, -T], [T, T, -T], [-T, T, -T], [-T, -T, T], [T, -T, T], [T, T, T], [-T, T, T]];
        const OCTA: [[f32; 3]; 6] =
            [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]];
        // Each solid as a few continuous pen paths over its edges.
        let (verts, paths): (&[[f32; 3]], &[&[usize]]) = match (ctx.params.complexity() * 2.99) as usize {
            0 => (&TETRA, &[&[0, 1, 2, 0, 3, 1], &[2, 3]]),
            1 => (&CUBE, &[&[0, 1, 2, 3, 0, 4, 5, 6, 7, 4], &[1, 5], &[2, 6], &[3, 7]]),
            _ => (&OCTA, &[&[0, 1, 2, 3, 0, 4, 2, 5, 0], &[1, 4, 3, 5, 1]]),
        };
        let a = self.spin.advance(ctx, 4.0) + ctx.time * 0.3;
        let b = a * 0.6 + 0.5;
        let s = ctx.params.size() * (0.55 + 0.12 * ctx.kick());
        let project = |v: &[f32; 3]| {
            let (x, z) = (v[0] * a.cos() + v[2] * a.sin(), -v[0] * a.sin() + v[2] * a.cos());
            let (y, z) = (v[1] * b.cos() - z * b.sin(), v[1] * b.sin() + z * b.cos());
            let persp = 3.0 / (3.0 - z);
            (s * x * persp, s * y * persp)
        };
        paths
            .iter()
            .enumerate()
            .map(|(i, path)| Stroke::open(path.iter().map(|&v| project(&verts[v])).collect(), ctx.color(i as f32 * 0.08)))
            .collect()
    }
}

/// A heart that beats with the music.
pub struct Heart;

impl Effect for Heart {
    fn name(&self) -> &'static str {
        "Herz"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let s = ctx.params.size() * (0.6 + 0.3 * ctx.kick()) / 17.0;
        let n = 120;
        let pts = (0..n)
            .map(|i| {
                let t = i as f32 / n as f32 * TAU;
                let x = 16.0 * t.sin().powi(3);
                let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                (s * x, s * (y + 2.5))
            })
            .collect();
        // Red by default; the colour knob and the auto mode still shift it.
        vec![Stroke::closed(pts, ctx.color(-ctx.params.hue()))]
    }
}

/// A star whose points and waist react to beat and bass.
#[derive(Default)]
pub struct Star {
    spin: Spin,
}

impl Effect for Star {
    fn name(&self) -> &'static str {
        "Stern"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 1.5) + PI / 2.0;
        let tips = 5 + ((ctx.params.complexity() * 4.99) as usize).min(4);
        let outer = ctx.params.size() * (0.7 + 0.25 * ctx.kick());
        let inner = outer * (0.35 + 0.3 * ctx.audio.bass);
        let pts = (0..tips * 2)
            .map(|i| {
                let a = rot + i as f32 / (tips * 2) as f32 * TAU;
                let r = if i % 2 == 0 { outer } else { inner };
                (r * a.cos(), r * a.sin())
            })
            .collect();
        vec![Stroke::closed(pts, ctx.color(0.0))]
    }
}

/// Text from a TrueType/OpenType font, drawn as letter outlines.
/// Complexity picks the mode: whole text, one word per beat, or a wave.
#[derive(Default)]
pub struct TextEffect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextMode {
    Whole,
    WordPerBeat,
    Wave,
}

impl TextMode {
    pub fn from_complexity(c: f32) -> Self {
        match (c * 2.99) as usize {
            0 => TextMode::Whole,
            1 => TextMode::WordPerBeat,
            _ => TextMode::Wave,
        }
    }
}

impl Effect for TextEffect {
    fn name(&self) -> &'static str {
        "Text"
    }
    fn is_ready(&self, text: &TextLayouts, _art: &Artwork) -> bool {
        !text.lines.is_empty()
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let mode = TextMode::from_complexity(ctx.params.complexity());
        let word;
        let lines: &[crate::font::TextShape] = match mode {
            TextMode::WordPerBeat if !ctx.text.words.is_empty() => {
                let i = (ctx.audio.beat_count % ctx.text.words.len() as u64) as usize;
                word = [ctx.text.words[i].clone()];
                &word
            }
            _ => &ctx.text.lines,
        };
        if lines.is_empty() {
            return Vec::new();
        }

        // Fit the block into a box that leaves room for the beat pulse.
        let cap = lines[0].cap_height;
        let spacing = cap * 1.6;
        let block_w = lines.iter().map(|l| l.width).fold(0.0, f32::max).max(1e-3);
        let block_h = cap + spacing * (lines.len() - 1) as f32;
        let size = ctx.params.size();
        let fit = (2.0 * size * 0.88 / block_w).min(2.0 * size * 0.6 / block_h);
        let s = fit * (1.0 + 0.12 * ctx.kick());
        let sway = ctx.params.rotation() * 0.15 * (ctx.time * ctx.params.speed()).sin();
        let (cs, sn) = (sway.cos(), sway.sin());
        let wave_t = ctx.time * ctx.params.speed() * 4.0;

        let mut strokes = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            let x0 = -line.width / 2.0;
            let y0 = block_h / 2.0 - cap - spacing * row as f32;
            for contour in &line.contours {
                let cx = contour.iter().map(|p| p.0).sum::<f32>() / contour.len() as f32;
                let pts = contour
                    .iter()
                    .map(|&(x, y)| {
                        let (px, mut py) = (s * (x0 + x), s * (y0 + y));
                        if mode == TextMode::Wave {
                            py += 0.08 * (px * 5.0 + wave_t).sin() * (0.5 + ctx.audio.level);
                        }
                        (px * cs - py * sn, px * sn + py * cs)
                    })
                    .collect();
                // Glyph outlines are already closed; a soft hue run across the text.
                strokes.push(Stroke::open(pts, ctx.color(0.18 * (x0 + cx) / block_w)));
            }
        }
        strokes
    }
}

/// The sound's own waveform bent into a ring, like the circular wave of
/// classic music visualizers. Above half complexity a second, mirrored ring
/// sits inside the first.
#[derive(Default)]
pub struct CircleWave {
    spin: Spin,
}

impl Effect for CircleWave {
    fn name(&self) -> &'static str {
        "Kreis-Welle"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let rot = self.spin.advance(ctx, 0.5);
        let wave = &ctx.audio.wave;
        let base = ctx.params.size() * (0.55 + 0.08 * ctx.kick());
        let amp = 0.2 + 0.35 * ctx.params.reaction();
        let ring = |scale: f32, sign: f32, hue: f32| {
            let pts = (0..WAVE_POINTS)
                .map(|i| {
                    let t = i as f32 / WAVE_POINTS as f32;
                    // Blend the end of the snapshot into its start so the
                    // ring closes without a step.
                    let blend = ((t - 0.85) / 0.15).clamp(0.0, 1.0);
                    let w = wave[i] * (1.0 - blend) + wave[0] * blend;
                    let r = base * scale * (1.0 + sign * amp * w);
                    let a = rot * sign + t * TAU;
                    (r * a.cos(), r * a.sin())
                })
                .collect();
            Stroke::closed(pts, ctx.color(hue))
        };
        let mut rings = vec![ring(1.0, 1.0, 0.0)];
        if ctx.params.complexity() >= 0.5 {
            rings.push(ring(0.5, -1.0, 0.18));
        }
        rings
    }
}

/// A shape trailed by its own echoes. Each echo is the shape as it was a
/// moment ago, pushed once more through a map that shrinks, turns and bends
/// it: the feedback loop of raster visualizers, applied to geometry. A kick
/// therefore travels inward through the echoes.
#[derive(Default)]
pub struct WarpEchoes {
    spin: Spin,
    /// (time, angle, size) of the leading shape, oldest first.
    history: VecDeque<(f32, f32, f32)>,
}

impl Effect for WarpEchoes {
    fn name(&self) -> &'static str {
        "Warp-Echos"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        const ECHOES: usize = 5;
        const EDGE_PIECES: usize = 8;
        let angle = self.spin.advance(ctx, 0.6);
        let size = ctx.params.size() * (0.78 + 0.22 * ctx.kick());
        if self.history.back().is_some_and(|h| h.0 > ctx.time) {
            self.history.clear(); // the clock was reset
        }
        self.history.push_back((ctx.time, angle, size));
        while self.history.len() > 240 {
            self.history.pop_front();
        }

        let sides = 3 + (ctx.params.complexity() * 3.99) as usize;
        let t = ctx.time * ctx.params.speed();
        let bend = 0.04 + 0.07 * ctx.audio.mid;
        let twist = 0.3 * ctx.params.rotation();
        let (cs, sn) = (twist.cos(), twist.sin());
        let feedback = |(x, y): (f32, f32)| {
            let (x, y) = (0.76 * (x * cs - y * sn), 0.76 * (x * sn + y * cs));
            (x + bend * (t * 0.9 + 3.3 * y).sin(), y + bend * (t * 1.1 + 2.9 * x).cos())
        };
        (0..ECHOES)
            .map(|k| {
                let when = ctx.time - k as f32 * 0.1;
                let &(_, a, s) = self.history.iter().rev().find(|h| h.0 <= when).unwrap_or(&self.history[0]);
                // Edges in pieces, so the map can bend them.
                let corners = polygon(0.0, 0.0, s, sides, a);
                let mut pts = Vec::with_capacity(sides * EDGE_PIECES);
                for i in 0..sides {
                    let (p, q) = (corners[i], corners[(i + 1) % sides]);
                    for j in 0..EDGE_PIECES {
                        let f = j as f32 / EDGE_PIECES as f32;
                        pts.push((p.0 + (q.0 - p.0) * f, p.1 + (q.1 - p.1) * f));
                    }
                }
                for _ in 0..k {
                    for p in &mut pts {
                        *p = feedback(*p);
                    }
                }
                Stroke::closed(pts, ctx.color(k as f32 * 0.07).scaled(0.8f32.powi(k as i32)))
            })
            .collect()
    }
}

/// The spectrum as a wireframe landscape: the front line is the sound right
/// now, the lines behind it are the moments before, moving away.
#[derive(Default)]
pub struct SpectrumGrid {
    /// Older spectra, newest first.
    history: VecDeque<[f32; SPECTRUM_BANDS]>,
    /// How far the newest stored line has moved back, 0..1.
    phase: f32,
    last_time: f32,
}

impl Effect for SpectrumGrid {
    fn name(&self) -> &'static str {
        "Spektrum-Gitter"
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let dt = (ctx.time - self.last_time).clamp(0.0, 0.1);
        self.last_time = ctx.time;
        let lines = 4 + (ctx.params.complexity() * 4.0) as usize;
        self.phase += dt * ctx.params.speed() * 4.0;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.history.push_front(ctx.audio.spectrum);
        }
        self.history.truncate(lines - 1);

        let s = ctx.params.size();
        let far = lines as f32 - 1.0;
        let lift = 0.6 + 0.4 * ctx.params.reaction();
        let line = |spectrum: &[f32; SPECTRUM_BANDS], depth: f32, index: usize| {
            let d = depth / far; // 0 at the front, 1 at the back
            let (half, y0, height) = (s * (1.0 - 0.45 * d), s * (-0.7 + 1.2 * d), s * 0.4 * (1.0 - 0.5 * d) * lift);
            // Each band is averaged with its neighbours: a ridge line instead
            // of a comb, which would cost the laser too many points.
            let band = |b: usize| spectrum[b.min(SPECTRUM_BANDS - 1)];
            let mut pts: Vec<(f32, f32)> = (0..SPECTRUM_BANDS)
                .map(|b| {
                    let v = 0.25 * band(b.saturating_sub(1)) + 0.5 * band(b) + 0.25 * band(b + 1);
                    (half * (b as f32 / (SPECTRUM_BANDS - 1) as f32 * 2.0 - 1.0), y0 + height * v)
                })
                .collect();
            // Alternate the direction so the beam does not fly back.
            if index % 2 == 1 {
                pts.reverse();
            }
            // The last line fades out as it reaches the back.
            let fade = (1.0 - 0.7 * d) * ((far - depth) * 2.0).clamp(0.0, 1.0);
            Stroke::open(pts, ctx.color(d * 0.25).scaled(fade))
        };
        let mut strokes = vec![line(&ctx.audio.spectrum, 0.0, 0)];
        for (i, spectrum) in self.history.iter().enumerate() {
            strokes.push(line(spectrum, i as f32 + self.phase, i + 1));
        }
        strokes
    }
}

/// Imported artwork (SVG), single or as a looped sequence. Complexity below
/// the middle keeps the artwork's own colours, above uses the show colour.
pub struct ArtEffect;

impl Effect for ArtEffect {
    fn name(&self) -> &'static str {
        "Grafik"
    }
    fn is_ready(&self, _text: &TextLayouts, art: &Artwork) -> bool {
        !art.is_empty()
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let art = ctx.art;
        if art.frames.is_empty() {
            return Vec::new();
        }
        // The speed knob's default plays a sequence at its own frame rate.
        let rate = art.fps * ctx.params.speed() / 0.8;
        let frame = &art.frames[(ctx.time * rate) as usize % art.frames.len()];
        let s = ctx.params.size() * (0.88 + 0.12 * ctx.kick());
        let sway = ctx.params.rotation() * 0.15 * (ctx.time * ctx.params.speed()).sin();
        let (cs, sn) = (sway.cos(), sway.sin());
        let own_colors = ctx.params.complexity() < 0.5 && ctx.look == Look::Colorful;
        frame
            .iter()
            .map(|stroke| {
                let pts = stroke.points.iter().map(|&(x, y)| (s * (x * cs - y * sn), s * (x * sn + y * cs))).collect();
                let color = if own_colors { stroke.color.scaled(ctx.params.brightness()) } else { ctx.color(0.0) };
                Stroke::open(pts, color)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{SafetyConfig, SafetyStage, SafetyStatus, Zone};

    /// These tests look at the pictures, not at the zone.
    const FULL: Zone = Zone { x0: -1.0, y0: -1.0, x1: 1.0, y1: 1.0 };
    use crate::scan::{ScanConfig, Scanner};

    /// Every effect, over a range of parameters and beat states, must produce
    /// in-range geometry that passes the safety stage as a normal frame.
    #[test]
    fn effects_produce_safe_frames() {
        let audio = AudioFeatures { bass: 0.8, mid: 0.5, high: 0.3, level: 0.7, ..AudioFeatures::busy() };
        let fonts = crate::font::system_fonts();
        let text = TextLayouts::new("LASER SHOW\nJETZT", crate::font::VectorFont::default_font(&fonts));
        let art = Artwork::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/svg/hampelmann"), 12.0).unwrap();
        for mut effect in all_effects() {
            for knob in [0.0, 0.5, 1.0] {
                let params = Params([knob; 8]);
                let mut scanner = Scanner::new(ScanConfig::default());
                let mut safety = SafetyStage::with_zone(SafetyConfig::default(), FULL);
                for step in 0..30 {
                    let ctx = EffectCtx {
                        text: &text,
                        art: &art,
                        look: Look::Colorful,
                        time: step as f32 / 60.0,
                        audio: &audio,
                        params: &params,
                        beat_pulse: (step % 10) as f32 / 10.0,
                        bar_pulse: 0.0,
                        hue_shift: 0.0,
                    };
                    let strokes = effect.render(&ctx);
                    for s in &strokes {
                        for &(x, y) in &s.points {
                            assert!(x.abs() <= 1.0 && y.abs() <= 1.0, "{} out of range", effect.name());
                        }
                    }
                    let pts = scanner.scan(&strokes);
                    let status = safety.apply(pts).report().status.clone();
                    if knob > 0.0 {
                        assert_eq!(status, SafetyStatus::Ok, "{} at knob {knob}", effect.name());
                    }
                }
            }
        }
    }
}
