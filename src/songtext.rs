//! The words of the song that is playing, each one when it is sung. In
//! instrumental parts a quiet line waits and draws together shortly before
//! the singing goes on.

use std::sync::Arc;

use crate::effects::{Effect, EffectCtx};
use crate::font::{TextLayouts, TextShape, VectorFont};
use crate::laser::Stroke;
use crate::lyrics::{Card, Lyrics, Now};
use crate::svg::Artwork;
use crate::title::smooth;

/// Without a song the effect shows the show's own text, one word after
/// another at this many seconds, with a break before it starts again.
const OWN_PACE: f32 = 0.7;
const OWN_BREAK: f32 = 3.0;
/// The quiet line starts to draw together this many seconds before the words.
const COUNTDOWN: f32 = 3.0;

#[derive(Default)]
pub struct SongText {
    /// The show's own text as if it were sung, and the text it is made of.
    own: (String, Arc<Lyrics>),
    /// The words on show, laid out once.
    drawn: Option<Drawn>,
}

struct Drawn {
    words: Vec<String>,
    font: std::path::PathBuf,
    font_index: u32,
    /// Each word and where it starts.
    shapes: Vec<(f32, TextShape)>,
    width: f32,
    cap: f32,
}

impl Drawn {
    fn new(card: &Card, font: &VectorFont) -> Self {
        let mut me = Self { words: card.words.iter().map(|w| w.text.clone()).collect(), font: font.info.path.clone(), font_index: font.info.index, shapes: Vec::new(), width: 0.0, cap: 0.7 };
        for word in &card.words {
            // Letters the font lacks would show as question marks.
            let text: String = word.text.chars().filter(|&c| font.knows(c)).collect();
            let shape = font.layout_line(&text);
            me.cap = shape.cap_height.clamp(0.2, 2.0);
            let gap = if me.width > 0.0 && shape.width > 0.0 { 0.4 * me.cap } else { 0.0 };
            let start = me.width + gap;
            me.width = start + shape.width;
            // Also when empty, so the words can still be counted.
            me.shapes.push((start, shape));
        }
        me
    }

    fn is_for(&self, card: &Card, font: &VectorFont) -> bool {
        self.font_index == font.info.index && self.font == font.info.path && self.words.iter().eq(card.words.iter().map(|w| &w.text))
    }
}

impl SongText {
    fn words(&mut self, ctx: &EffectCtx, card: &Card, word: usize, at: f32) -> Vec<Stroke> {
        let Some(font) = &ctx.text.font else { return Vec::new() };
        if !self.drawn.as_ref().is_some_and(|d| d.is_for(card, font)) {
            self.drawn = Some(Drawn::new(card, font));
        }
        let Some(drawn) = &self.drawn else { return Vec::new() };
        let size = ctx.params.size();
        let fit = ((2.4 * size).min(1.84) / drawn.width.max(1e-3)).min(2.0 * size * 0.42 / drawn.cap);
        // Comes up quickly, nods to the beat, and fades once it is sung.
        let s = fit * (0.88 + 0.12 * smooth((at - card.start) / 0.12)) * (1.0 + 0.06 * ctx.kick());
        let after = 1.0 - 0.6 * smooth((at - card.end) / 0.4);
        // A new colour for every line of the lyrics.
        let color = ctx.color(0.13 * (card.line % 100) as f32);
        let mut strokes = Vec::new();
        for (i, (start, shape)) in drawn.shapes.iter().enumerate() {
            // What is still to come is there already, but dim.
            let light = if i == word { 1.0 } else if i < word { 0.55 } else { 0.3 };
            let place = |&(x, y): &(f32, f32)| (s * (start + x - drawn.width / 2.0), s * (y - drawn.cap / 2.0));
            strokes.extend(shape.contours.iter().map(|c| Stroke::open(c.iter().map(place).collect(), color.scaled(light * after))));
        }
        strokes
    }
}

/// The line for instrumental parts and pauses.
fn quiet(ctx: &EffectCtx, left: Option<f32>) -> Vec<Stroke> {
    let near = 1.0 - smooth(left.unwrap_or(f32::MAX) / COUNTDOWN);
    let half = ctx.params.size() * 0.8 * (1.0 - 0.75 * near);
    let height = ctx.params.size() * (0.05 + 0.12 * ctx.audio.level.clamp(0.0, 1.0)) * (1.0 - near);
    let t = ctx.time * 1.5;
    let point = |i: i32| {
        let u = i as f32 / 30.0; // -1..1
        (half * u, height * (1.0 - u * u) * (u * 5.0 + t).sin())
    };
    vec![Stroke::open((-30..=30).map(point).collect(), ctx.color(0.0).scaled(0.4 + 0.4 * near))]
}

impl Effect for SongText {
    fn name(&self) -> &'static str {
        "Songtext"
    }
    fn is_ready(&self, text: &TextLayouts, _art: &Artwork) -> bool {
        text.song.is_some() || !text.lines.is_empty()
    }
    /// Only with real lyrics: the own text has effects of its own.
    fn suits_auto(&self, text: &TextLayouts, _art: &Artwork) -> bool {
        text.font.is_some() && text.song.as_ref().is_some_and(|s| s.at.is_some_and(|at| at < s.lyrics.end()))
    }
    fn render(&mut self, ctx: &EffectCtx) -> Vec<Stroke> {
        let (lyrics, at) = match &ctx.text.song {
            Some(song) => (song.lyrics.clone(), song.at),
            None => {
                if self.own.0 != ctx.text.text {
                    self.own = (ctx.text.text.clone(), Arc::new(Lyrics::evenly(&ctx.text.text, OWN_PACE)));
                }
                let lyrics = self.own.1.clone();
                let at = ctx.time.rem_euclid(lyrics.end() + OWN_BREAK);
                (lyrics, Some(at))
            }
        };
        let Some(at) = at else { return quiet(ctx, None) };
        match lyrics.now(at) {
            Now::Words { card, word, .. } => {
                let strokes = self.words(ctx, card, word, at);
                // Nothing to draw, for want of the letters.
                if strokes.is_empty() { quiet(ctx, None) } else { strokes }
            }
            Now::Quiet { left } => quiet(ctx, left),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AudioFeatures;
    use crate::font::system_fonts;
    use crate::lyrics::Sung;
    use crate::safety::SafetyStatus;
    use crate::show::ShowEngine;

    fn music(step: u64) -> AudioFeatures {
        AudioFeatures { beat_count: step / 30, beat_phase: (step % 30) as f32 / 30.0, bar_beat: (step / 30 % 4) as u32, bpm: 120.0, ..AudioFeatures::busy() }
    }

    fn show(lyrics: &str) -> Option<ShowEngine> {
        let mut show = ShowEngine::default();
        show.set_text("LASER", Some(VectorFont::default_font(&system_fonts())?));
        show.text.song = Some(Sung { lyrics: Arc::new(Lyrics::parse(lyrics)), at: Some(0.0) });
        show.select(show.effect_index("Songtext").unwrap());
        Some(show)
    }

    /// Invented lines, with short, long and accented words: always something
    /// to see, never a standing beam, never cut, mostly at full speed.
    #[test]
    fn a_whole_song_is_drawn_well() {
        let Some(mut show) = show("[00:02.00]Die Lampe malt im Nebel Kreise\n[00:05.00]und Übermut tanzt mit\n[00:07.00]\n[00:13.00]Wolkenkratzerhöhe ruft!") else { return };
        let (mut full, mut ticks) = (0, 0);
        for step in 0..1200u64 {
            let time = step as f32 / 60.0;
            show.text.song.as_mut().unwrap().at = Some(time);
            let frame = show.frame(time, &music(step));
            assert_eq!(frame.report().status, SafetyStatus::Ok, "at {time}");
            assert!(frame.report().lit_points > 10, "nothing to see at {time}");
            assert_eq!(frame.report().zone_blanked, 0, "too large at {time}");
            assert!(show.refresh_hz() >= 30.0, "{} Hz at {time}", show.refresh_hz());
            ticks += 1;
            full += u32::from(show.refresh_hz() == 60.0);
        }
        assert!(full * 10 >= ticks * 7, "60 Hz in only {full} of {ticks} ticks");
    }

    #[test]
    fn a_pause_and_an_instrumental_part_show_the_quiet_line() {
        let Some(mut show) = show("[00:02.00]Lampe<00:03.00>\n[00:20.00]Ende") else { return };
        let mut strokes = |at: Option<f32>| {
            show.text.song.as_mut().unwrap().at = at;
            let params = show.params;
            let ctx = EffectCtx { time: 1.0, audio: &music(3), params: &params, beat_pulse: 0.0, bar_pulse: 0.0, hue_shift: 0.0, text: &show.text, art: &show.art, look: show.look };
            let picture = SongText::default().render(&ctx);
            let reach = picture.iter().flat_map(|s| &s.points).map(|p| p.0.abs()).fold(0.0, f32::max);
            (picture.len(), reach)
        };
        assert!(strokes(Some(2.5)).0 > 5, "five letters");
        for at in [None, Some(0.0), Some(10.0), Some(19.9), Some(99.0), Some(f32::NAN)] {
            assert_eq!(strokes(at).0, 1, "at {at:?}");
        }
        assert!(strokes(Some(19.9)).1 < 0.5 * strokes(Some(10.0)).1, "it draws together before the words");
    }

    #[test]
    fn the_auto_mode_takes_it_only_while_there_are_lyrics() {
        let Some(mut show) = show("[00:00.00]Lampe\n[05:00.00]Ende") else { return };
        let idx = show.effect_idx;
        let run = |show: &mut ShowEngine, beats: std::ops::Range<u64>| {
            show.auto_mode = true;
            show.params.0[7] = 0.0;
            beats.filter(|&b| {
                show.frame(b as f32 * 0.5, &AudioFeatures { beat_count: b, bar_beat: (b % 4) as u32, ..Default::default() });
                show.effect_idx == idx
            }).count()
        };
        assert!(run(&mut show, 1..2000) > 0);
        // The next song has none: away with it at the next bar.
        show.select(idx);
        show.text.song = None;
        assert!(run(&mut show, 2000..4000) <= 4);
        assert!(show.is_ready(idx), "by hand it still shows the own text");
    }

    #[test]
    fn a_new_text_or_font_keeps_the_song() {
        let Some(mut show) = show("[00:01.00]Lampe") else { return };
        show.set_text("ANDERS", None);
        assert!(show.text.song.is_some());
        assert_eq!(show.frame(1.0, &music(1)).report().status, SafetyStatus::Ok, "without a font: the quiet line");
    }
}
