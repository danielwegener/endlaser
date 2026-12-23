//! A title sequence for the show's text: a line opens under each row, the
//! letters come out of it one by one, the title stands and pulses, then
//! everything folds back into the line. Runs in time with the beat and
//! takes its time: most of the sequence is the build-up.

use crate::effects::{Effect, EffectCtx};
use crate::font::TextLayouts;
use crate::laser::Stroke;
use crate::svg::Artwork;

/// The sequence in beats, at the default speed.
const LINE_IN: f32 = 4.0;
const LETTERS_DONE: f32 = 22.0;
const LETTER_TIME: f32 = 3.0;
const HOLD_END: f32 = 28.0;
const LETTERS_GONE: f32 = 30.5;
const LETTER_OUT: f32 = 1.0;
const TOTAL: f32 = 32.0;

/// Complexity picks how the letters appear.
#[derive(Clone, Copy, PartialEq)]
enum Entrance {
    /// They grow upwards out of the line.
    Rise,
    /// The beam writes them, outline by outline.
    Write,
}

#[derive(Default)]
pub struct TitleCard {
    /// Position in the sequence, in beats.
    clock: f32,
    last_time: f32,
    last_beat: u64,
}

impl TitleCard {
    /// Moves the clock on with the tempo and keeps it on the beat.
    fn advance(&mut self, ctx: &EffectCtx) {
        let dt = ctx.time - self.last_time;
        self.last_time = ctx.time;
        if !(0.0..0.5).contains(&dt) {
            // Shown again after a break: start from the top.
            self.clock = 0.0;
            self.last_beat = ctx.audio.beat_count;
            return;
        }
        let speed = ctx.params.speed();
        let pace = if speed < 0.6 {
            0.5
        } else if speed < 1.4 {
            1.0
        } else {
            2.0
        };
        self.clock += dt * ctx.audio.bpm.clamp(40.0, 240.0) / 60.0 * pace;
        if ctx.audio.beat_count != self.last_beat {
            self.last_beat = ctx.audio.beat_count;
            // A beat just fell: pull the clock onto the nearest step.
            let step = if pace < 1.0 { 0.5 } else { 1.0 };
            let nearest = (self.clock / step).round() * step;
            if (nearest - self.clock).abs() < 0.3 * step {
                self.clock = nearest;
            }
        }
        self.clock %= TOTAL;
    }
}

pub(crate) fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Eases out and swings a little past 1 before settling.
pub(crate) fn swing(t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.70158 * u * u * u + 1.70158 * u * u
}

/// The stretch of a polyline between two distances along it.
pub(crate) fn stretch(pts: &[(f32, f32)], from: f32, to: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    let mut walked = 0.0;
    for w in pts.windows(2) {
        let len = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        let (a, b) = (from.max(walked), to.min(walked + len));
        if b > a && len > 0.0 {
            let at = |d: f32| {
                let t = (d - walked) / len;
                (w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t)
            };
            if out.is_empty() {
                out.push(at(a));
            }
            out.push(at(b));
        }
        walked += len;
    }
    out
}

pub(crate) fn length(pts: &[(f32, f32)]) -> f32 {
    pts.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum()
}

impl Effect for TitleCard {
    fn name(&self) -> &'static str {
        "Titel"
    }
    fn is_ready(&self, text: &TextLayouts, _art: &Artwork) -> bool {
        !text.lines.is_empty()
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let lines = &ctx.text.lines;
        if lines.is_empty() {
            return Vec::new();
        }
        self.advance(ctx);
        let clock = self.clock;
        let entrance = if ctx.params.complexity() < 0.5 { Entrance::Rise } else { Entrance::Write };

        // The block of text with a line under every row, fitted like the
        // text effect, with room for the swing and the beat pulse.
        let cap = lines[0].cap_height;
        let (spacing, drop) = (cap * 1.75, cap * 0.28);
        let block_w = lines.iter().map(|l| l.width).fold(0.0, f32::max).max(1e-3) * 1.06;
        let block_h = cap + drop + spacing * (lines.len() - 1) as f32;
        let size = ctx.params.size();
        let fit = (2.0 * size * 0.86 / block_w).min(2.0 * size * 0.55 / block_h);
        let standing = (LETTERS_DONE..HOLD_END).contains(&clock);
        let s = fit * if standing { 1.0 + 0.07 * ctx.kick() } else { 1.0 };

        // The line opens from the middle and closes at the very end.
        let open = smooth(clock / LINE_IN).min(smooth((TOTAL - clock) / (TOTAL - LETTERS_GONE)));
        let letters: usize = lines.iter().map(|l| l.glyphs.len()).sum();
        let gaps = letters.saturating_sub(1).max(1) as f32;
        let (stagger_in, stagger_out) = ((LETTERS_DONE - LINE_IN - LETTER_TIME) / gaps, (LETTERS_GONE - HOLD_END - LETTER_OUT) / gaps);

        let mut strokes = Vec::new();
        let mut index = 0;
        for (row, line) in lines.iter().enumerate() {
            let x0 = -line.width / 2.0;
            let base = block_h / 2.0 - cap - spacing * row as f32;
            let rule = base - drop;
            let half = line.width * 0.53 * (0.12 + 0.88 * open);
            if open > 0.0 {
                strokes.push(Stroke::open(vec![(-s * half, s * rule), (s * half, s * rule)], ctx.steady_color(0.07).scaled(0.4 + 0.6 * open)));
            }
            for glyph in &line.glyphs {
                // 0 = not there yet, 1 = standing; `leaving` on the way out.
                let i = index as f32;
                index += 1;
                let leaving = clock >= HOLD_END;
                let shown = if leaving {
                    1.0 - ((clock - HOLD_END - (letters as f32 - 1.0 - i) * stagger_out) / LETTER_OUT).clamp(0.0, 1.0)
                } else {
                    ((clock - LINE_IN - i * stagger_in) / LETTER_TIME).clamp(0.0, 1.0)
                };
                if shown <= 0.01 {
                    continue;
                }
                let contours = &line.contours[glyph.clone()];
                // One colour family for the whole title, set by the hue knob alone:
                // the auto mode's colour changes would tear the sequence apart.
                let color = ctx.steady_color(0.07 * i / gaps);
                let place = |(x, y): (f32, f32), grow: f32| (s * (x0 + x), s * (rule + (base + y - rule) * grow));
                match entrance {
                    Entrance::Rise => {
                        let grow = if leaving { smooth(shown) } else { swing(shown) };
                        for c in contours {
                            strokes.push(Stroke::open(c.iter().map(|&p| place(p, grow)).collect(), color.scaled(0.3 + 0.7 * shown)));
                        }
                    }
                    Entrance::Write => {
                        // Written from the start of the outline, and wiped
                        // away from the start again.
                        let total: f32 = contours.iter().map(|c| length(c)).sum();
                        let (mut from, mut to) = if leaving { ((1.0 - shown) * total, total) } else { (0.0, shown * total) };
                        for c in contours {
                            let len = length(c);
                            let part = stretch(c, from, to);
                            if part.len() > 1 {
                                strokes.push(Stroke::open(part.into_iter().map(|p| place(p, 1.0)).collect(), color));
                            }
                            from -= len;
                            to -= len;
                        }
                    }
                }
            }
        }
        strokes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AudioFeatures;
    use crate::effects::{Look, Params};
    use crate::font::{VectorFont, system_fonts};
    use crate::safety::{SafetyConfig, SafetyStage, SafetyStatus, Zone};

    /// These tests look at the pictures, not at the zone.
    const FULL: Zone = Zone { x0: -1.0, y0: -1.0, x1: 1.0, y1: 1.0 };
    use crate::scan::{ScanConfig, Scanner};

    #[test]
    fn stretch_cuts_by_distance() {
        let path = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)];
        assert_eq!(stretch(&path, 0.5, 1.5), vec![(0.5, 0.0), (1.0, 0.0), (1.0, 0.5)]);
        assert!(stretch(&path, 3.0, 4.0).is_empty());
        assert_eq!(length(&path), 2.0);
    }

    /// The whole sequence, in both entrances: in range, safe, never cut,
    /// with the full title standing in the middle and gone at the end.
    #[test]
    fn the_sequence_runs_safely_from_line_to_line() {
        let Some(font) = VectorFont::default_font(&system_fonts()) else { return };
        let text = TextLayouts::new("HALLO\nWELT", Some(font));
        let all: usize = text.lines.iter().map(|l| l.contours.len()).sum();
        let art = Artwork::default();
        for complexity in [0.2, 0.8] {
            let mut params = Params::default();
            params.0[3] = complexity;
            let mut effect = TitleCard::default();
            let mut scanner = Scanner::new(ScanConfig::default());
            let mut safety = SafetyStage::with_zone(SafetyConfig::default(), FULL);
            let (mut most, mut at_end) = (0, 0);
            // 120 BPM: 32 beats take 16 seconds.
            for step in 0..960u64 {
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
                assert!(strokes.iter().flat_map(|s| &s.points).all(|&(x, y)| x.abs() <= 1.0 && y.abs() <= 1.0));
                let pts = scanner.scan(&strokes);
                assert!(pts.len() < 1500, "step {step}: the picture would be cut");
                assert_eq!(safety.apply(pts).report().status, SafetyStatus::Ok, "step {step}");
                most = most.max(strokes.len());
                at_end = strokes.len();
            }
            assert_eq!(most, all + text.lines.len(), "the full title plus its lines");
            assert!(at_end <= text.lines.len(), "only the lines are left at the end");
        }
    }
}
