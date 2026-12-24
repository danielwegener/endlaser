//! Lyrics with time stamps: reads the LRC format, spreads the words over
//! their line, and finds the right file for a song in a folder.
//!
//! LRC is plain text, one line of lyrics after another:
//! `[01:02.50]words of the line`. A line may have several stamps (a refrain),
//! single words may have their own (`<01:02.90>`), and tags such as `[ar:…]`
//! or `[offset:…]` describe the file. Files come from anywhere, so nothing in
//! them is trusted: everything has a limit, and what makes no sense is skipped.
//!
//! Lyrics are protected by copyright. None are in this repository, and tests
//! use invented lines.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::now_playing::Track;

/// Limits for one file.
const MAX_BYTES: u64 = 1_000_000;
const MAX_LINES: usize = 2_000;
const MAX_LINE_WORDS: usize = 60;
const MAX_WORD: usize = 24;
/// Limits for a folder of files.
const MAX_FILES: usize = 5_000;
const MAX_DEPTH: usize = 4;

/// Short words are shown together, up to this many letters ...
const CARD_LETTERS: usize = 9;
/// ... unless they are up long enough, in seconds, to be read alone.
const CARD_TIME: f32 = 0.5;
/// Between two cards this far apart, in seconds, the words make way for
/// something quiet.
const GAP: f32 = 1.5;
/// How long the words stay after the last one was sung.
const LINGER: f32 = 0.5;

/// A word and when it is sung, in seconds from the start of the song.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    /// In capitals, without commas and quotes: easier to read and to draw.
    pub text: String,
    pub start: f32,
}

/// What is shown at one time: a word, or a few short ones.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// Which line of the lyrics it belongs to.
    pub line: usize,
    /// Never empty.
    pub words: Vec<Word>,
    pub start: f32,
    /// When the last word has been sung.
    pub end: f32,
}

/// What the file says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// In seconds.
    pub length: Option<f32>,
    /// By how much the lyrics come sooner, in seconds.
    offset: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    pub tags: Tags,
    /// In the order they are sung.
    pub cards: Vec<Card>,
    /// How many lines have words.
    pub lines: usize,
}

/// What to show at some moment.
#[derive(Debug, PartialEq)]
pub enum Now<'a> {
    Words {
        /// The card's number, to notice a new one.
        index: usize,
        card: &'a Card,
        /// Which of its words is being sung.
        word: usize,
    },
    /// Nobody sings. `left`: seconds until the next words, if there are any.
    Quiet { left: Option<f32> },
}

/// A song's lyrics and where in the song we are, for the effect.
#[derive(Clone, Debug, Default)]
pub struct Sung {
    pub lyrics: Arc<Lyrics>,
    /// Seconds into the lyrics. None while the song is paused.
    pub at: Option<f32>,
}

impl Lyrics {
    pub fn parse(text: &str) -> Self {
        let mut tags = Tags::default();
        let mut lines: Vec<(f32, Timed)> = Vec::new();
        for raw in text.split(['\n', '\r']) {
            let (stamps, rest) = line_stamps(raw, &mut tags);
            let Some(&first) = stamps.first() else { continue };
            let timed = Timed::read(rest, first);
            lines.extend(stamps.iter().map(|&s| (s, timed.moved(s - first))));
            if lines.len() >= MAX_LINES {
                break;
            }
        }
        lines.truncate(MAX_LINES);
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        // A second line at the same time is a translation.
        lines.dedup_by(|b, a| b.0 - a.0 < 0.02 && !a.1.words.is_empty());

        let mut lyrics = Self { tags, ..Default::default() };
        for (i, (start, timed)) in lines.iter().enumerate() {
            if timed.words.is_empty() {
                continue; // it only ends the line before
            }
            let next = lines.get(i + 1).map_or(f32::MAX, |l| l.0);
            let words = timed.spread(*start, next, lyrics.tags.offset);
            lyrics.add_line(words);
        }
        lyrics
    }

    /// Text without stamps, one word after another at an even pace.
    pub fn evenly(text: &str, pace: f32) -> Self {
        let mut lyrics = Self::default();
        let mut at = pace;
        for line in text.lines().take(MAX_LINES) {
            let words: Vec<Word> = line.split_whitespace().filter_map(shown).take(MAX_LINE_WORDS).map(|text| {
                at += pace;
                Word { text, start: at - pace }
            }).collect();
            if !words.is_empty() {
                lyrics.add_line((words, at));
            }
        }
        lyrics
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// When the last word has been sung.
    pub fn end(&self) -> f32 {
        self.cards.last().map_or(0.0, |c| c.end)
    }

    /// Puts the words of a line onto cards.
    fn add_line(&mut self, (words, end): (Vec<Word>, f32)) {
        let line = self.lines;
        self.lines += 1;
        let mut words = words.into_iter().peekable();
        while let Some(first) = words.next() {
            let start = first.start;
            let mut card = Card { line, start, end, words: vec![first] };
            let mut letters = card.words[0].text.chars().count();
            while let Some(next) = words.peek() {
                letters += 1 + next.text.chars().count();
                if letters > CARD_LETTERS || next.start - start >= CARD_TIME {
                    card.end = next.start;
                    break;
                }
                card.words.extend(words.next());
            }
            self.cards.push(card);
        }
    }

    /// What to show `at` seconds into the song.
    pub fn now(&self, at: f32) -> Now<'_> {
        if !at.is_finite() {
            return Now::Quiet { left: None };
        }
        let next = self.cards.partition_point(|c| c.start <= at);
        let left = self.cards.get(next).map(|c| c.start - at);
        let Some(index) = next.checked_sub(1) else { return Now::Quiet { left } };
        let card = &self.cards[index];
        let gap = self.cards.get(next).map_or(f32::MAX, |c| c.start - card.end);
        if at > card.end + LINGER && gap > GAP {
            return Now::Quiet { left };
        }
        let word = card.words.partition_point(|w| w.start <= at).saturating_sub(1);
        Now::Words { index, card, word }
    }
}

/// `mm:ss`, `mm:ss.x` up to `mm:ss.xxx`, also with a colon before the rest.
fn stamp(text: &str) -> Option<f32> {
    let digits = |s: &str, most: usize| (1..=most).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let (minutes, rest) = text.trim().split_once(':')?;
    let (seconds, part) = rest.split_once(['.', ':']).unwrap_or((rest, "0"));
    if !digits(minutes, 3) || !digits(seconds, 2) || !digits(part, 3) {
        return None;
    }
    let part = part.parse::<f32>().ok()? / 10f32.powi(part.len() as i32);
    Some(minutes.parse::<f32>().ok()? * 60.0 + seconds.parse::<f32>().ok()? + part)
}

/// Takes the stamps off the start of a line, and notes a tag.
fn line_stamps<'a>(raw: &'a str, tags: &mut Tags) -> (Vec<f32>, &'a str) {
    let mut stamps = Vec::new();
    let mut rest = raw.trim_start_matches('\u{feff}').trim();
    while let Some((inside, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        match stamp(inside) {
            Some(s) if stamps.len() < 100 => stamps.push(s),
            Some(_) => {}
            None if stamps.is_empty() => tags.note(inside),
            None => break,
        }
        rest = after.trim_start();
    }
    (stamps, rest)
}

impl Tags {
    fn note(&mut self, inside: &str) {
        let Some((key, value)) = inside.split_once(':') else { return };
        let text = || value.chars().filter(|c| !c.is_control()).take(300).collect::<String>().trim().to_string();
        match key.trim().to_lowercase().as_str() {
            "ti" => self.title = text(),
            "ar" => self.artist = text(),
            "al" => self.album = text(),
            "length" => self.length = stamp(value),
            // Milliseconds; plus means sooner. More than a minute is a mistake.
            "offset" => self.offset = value.trim().parse::<f32>().ok().filter(|ms| ms.abs() <= 60_000.0).unwrap_or(0.0) / 1000.0,
            _ => {}
        }
    }
}

/// How a word is shown. None if nothing is left of it.
fn shown(word: &str) -> Option<String> {
    let plain = |c: &char| c.is_alphanumeric() || matches!(*c, '\'' | '’' | '-' | '!' | '?' | '&' | '%' | '+' | '$' | '€' | '/');
    let text: String = word.chars().filter(plain).flat_map(char::to_uppercase).take(MAX_WORD).collect();
    let text = text.trim_matches('-');
    text.chars().any(char::is_alphanumeric).then(|| text.to_string())
}

/// The words of a line, some of them with a stamp of their own.
#[derive(Default)]
struct Timed {
    words: Vec<(Option<f32>, String)>,
    /// A stamp after the last word: when it ends.
    end: Option<f32>,
}

impl Timed {
    fn read(rest: &str, start: f32) -> Self {
        let mut raw: Vec<(Option<f32>, String)> = Vec::new();
        let (mut at, mut rest, mut joined) = (Some(start), rest, false);
        loop {
            // The next `<…>` that is a stamp; any other is text.
            let mark = rest.match_indices('<').find_map(|(i, _)| {
                let (inside, _) = rest[i + 1..].split_once('>')?;
                Some((i, i + inside.len() + 2, stamp(inside)?))
            });
            let text = mark.map_or(rest, |(i, ..)| &rest[..i]);
            for (i, word) in text.split_whitespace().enumerate() {
                // A stamp in the middle of a word does not cut it in two.
                match raw.last_mut() {
                    Some(last) if i == 0 && joined && !text.starts_with(char::is_whitespace) => last.1.push_str(word),
                    _ => raw.push((at.take(), word.to_string())),
                }
            }
            if !text.is_empty() {
                joined = !text.ends_with(char::is_whitespace);
            }
            let Some((_, after, s)) = mark else { break };
            (at, rest) = (Some(s), &rest[after..]);
            if raw.len() > MAX_LINE_WORDS {
                break;
            }
        }
        // A stamp nobody took came after the last word.
        let end = at.filter(|_| !raw.is_empty());
        let words = raw.into_iter().filter_map(|(at, w)| Some((at, shown(&w)?))).take(MAX_LINE_WORDS).collect();
        Self { words, end }
    }

    /// The same line, sung again later.
    fn moved(&self, by: f32) -> Self {
        Self { words: self.words.iter().map(|(at, w)| (at.map(|a| a + by), w.clone())).collect(), end: self.end.map(|e| e + by) }
    }

    /// Gives every word its time: stamps count, and between them longer words
    /// take longer. Returns the end of the line as well.
    fn spread(&self, start: f32, next: f32, sooner: f32) -> (Vec<Word>, f32) {
        let weight = |w: &str| w.chars().count() as f32 + 2.0;
        // Nobody sings slower than this, so before an instrumental part the
        // words do not stretch into it.
        let slowest = 0.8 + 0.18 * self.words.iter().map(|(_, w)| weight(w)).sum::<f32>();
        let stamped = self.words.iter().filter_map(|w| w.0).fold(start, f32::max);
        let end = self.end.unwrap_or(stamped.max(start + slowest)).clamp(start, next.max(start));

        let mut out: Vec<Word> = Vec::new();
        while out.len() < self.words.len() {
            // The next word and those after it without a stamp.
            let rest = &self.words[out.len()..];
            let run = 1 + rest[1..].iter().take_while(|w| w.0.is_none()).count();
            let earliest = out.last().map_or(start, |w| w.start);
            let from = rest[0].0.unwrap_or(start).clamp(earliest, end);
            let to = rest.get(run).and_then(|w| w.0).unwrap_or(end).clamp(from, end);
            let all: f32 = rest[..run].iter().map(|(_, w)| weight(w)).sum();
            let mut done = 0.0;
            for (_, text) in &rest[..run] {
                out.push(Word { text: text.clone(), start: from + (to - from) * done / all });
                done += weight(text);
            }
        }
        out.iter_mut().for_each(|w| w.start -= sooner);
        (out, end - sooner)
    }
}

// --- Finding the lyrics for a song.

/// A place where lyrics come from: a folder, or LRCLIB (`lrclib.rs`). `find`
/// may take its time; it runs on a thread of its own.
pub trait LyricsSource: Send {
    /// None: this place has nothing for the song.
    fn find(&self, track: &Track) -> Result<Option<Lyrics>, String>;
}

/// A folder with `.lrc` files, also in folders inside it.
pub struct LyricsFolder(pub PathBuf);

impl LyricsSource for LyricsFolder {
    fn find(&self, track: &Track) -> Result<Option<Lyrics>, String> {
        if !self.0.is_dir() {
            return Err(format!("Den Ordner {} gibt es nicht.", self.0.display()));
        }
        let mut files: Vec<(u32, PathBuf)> = lrc_files(&self.0)
            .into_iter()
            .filter_map(|path| {
                let points = fit(track, &path, &read_start(&path, 4_000).map(|t| tags_of(&t)).unwrap_or_default());
                (points > 0).then_some((points, path))
            })
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        // The best one that has time stamps.
        Ok(files.iter().filter_map(|(_, path)| read_file(path).ok()).next())
    }
}

/// Reads one file. An error says, in German, what is wrong with it.
pub fn read_file(path: &Path) -> Result<Lyrics, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        return Err(format!("{name} ist zu groß für einen Songtext."));
    }
    let text = read_start(path, MAX_BYTES).ok_or_else(|| format!("{name} lässt sich nicht lesen."))?;
    let lyrics = Lyrics::parse(&text);
    if lyrics.is_empty() {
        return Err(format!("In {name} stehen keine Zeilen mit Zeitangabe."));
    }
    Ok(lyrics)
}

pub fn is_lyrics_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lrc"))
}

/// True if there is at least one `.lrc` file in the folder.
pub fn holds_lyrics(folder: &Path) -> bool {
    !lrc_files(folder).is_empty()
}

fn lrc_files(folder: &Path) -> Vec<PathBuf> {
    let (mut files, mut folders, mut seen) = (Vec::new(), vec![(folder.to_path_buf(), 0)], 0);
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for path in entries.flatten().map(|e| e.path()) {
            seen += 1;
            if files.len() >= MAX_FILES || seen > 10 * MAX_FILES {
                return files;
            }
            if is_lyrics_file(&path) {
                files.push(path);
            } else if depth < MAX_DEPTH && path.is_dir() {
                folders.push((path, depth + 1));
            }
        }
    }
    files
}

/// The start of a text file: UTF-8, UTF-16 with its mark, or old Latin-1.
fn read_start(path: &Path, bytes: u64) -> Option<String> {
    let mut data = Vec::new();
    std::fs::File::open(path).ok()?.take(bytes).read_to_end(&mut data).ok()?;
    let wide = |join: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = data[2..].chunks_exact(2).map(|p| join([p[0], p[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    Some(match (&data[..], std::str::from_utf8(&data)) {
        ([0xff, 0xfe, ..], _) => wide(u16::from_le_bytes),
        ([0xfe, 0xff, ..], _) => wide(u16::from_be_bytes),
        (_, Ok(text)) => text.to_string(),
        // Cut in the middle of a letter.
        (_, Err(e)) if e.error_len().is_none() => String::from_utf8_lossy(&data[..e.valid_up_to()]).into_owned(),
        _ => data.iter().map(|&b| b as char).collect(),
    })
}

fn tags_of(text: &str) -> Tags {
    let mut tags = Tags::default();
    for line in text.split(['\n', '\r']) {
        line_stamps(line, &mut tags);
    }
    tags
}

/// How well a file fits a song. 0: not at all.
fn fit(track: &Track, path: &Path, tags: &Tags) -> u32 {
    let artist = plain(&track.artist);
    let stem = without_brackets(&path.file_stem().unwrap_or_default().to_string_lossy());
    let file = plain(&stem);
    let halves: Vec<(String, String)> = stem.match_indices(" - ").map(|(i, dash)| (plain(&stem[..i]), plain(&stem[i + dash.len()..]))).collect();
    // "03 Artist - Title" is a file from an album.
    let unnumbered = file.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start();
    let by_title = |title: &str| -> u32 {
        if title.is_empty() {
            return 0;
        }
        let has_artist = |other: &str| artist.is_empty() || holds(other, &artist) || (!other.is_empty() && holds(&artist, other));
        if plain(&tags.title) == title && has_artist(&plain(&tags.artist)) {
            return 4;
        }
        // More artists than Spotify names, or the other way round.
        if halves.iter().any(|(a, b)| (b == title && has_artist(a)) || (a == title && has_artist(b))) {
            return 3;
        }
        for name in [file.as_str(), unnumbered] {
            if !artist.is_empty() && (name == format!("{artist} {title}") || name == format!("{title} {artist}")) {
                return 4;
            }
            // Only the title, and nothing in the file against it.
            if name == title && (tags.artist.is_empty() || has_artist(&plain(&tags.artist))) {
                return 1;
            }
        }
        0
    };
    // First the full title, then without "- Remastered" or "(feat. …)".
    let full = by_title(&plain(&track.title));
    let short = without_brackets(track.title.split(" - ").next().unwrap_or_default());
    let points = if full > 0 { full * 2 } else { (by_title(&plain(&short)) * 2).saturating_sub(1) };
    if points == 0 {
        return 0;
    }
    let same_album = !tags.album.is_empty() && plain(&tags.album) == plain(&track.album);
    let same_length = track.length > 0.0 && tags.length.is_some_and(|l| (l - track.length).abs() < 4.0);
    points + u32::from(same_album) + 2 * u32::from(same_length)
}

/// True if `part` stands in `text` as whole words.
fn holds(text: &str, part: &str) -> bool {
    format!(" {text} ").contains(&format!(" {part} "))
}

/// Without what stands in brackets, unless that is everything.
fn without_brackets(text: &str) -> String {
    let (mut out, mut depth) = (String::new(), 0usize);
    for c in text.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    if out.trim().is_empty() { text.to_string() } else { out }
}

/// Lower case letters and digits with single spaces between the words, to
/// compare names. Accents go, because file names store them in several ways.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
        } else if !matches!(c, '\'' | '’' | '`' | '\u{300}'..='\u{36f}') && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All lines here are invented.
    fn starts(lyrics: &Lyrics) -> Vec<(String, f32)> {
        lyrics.cards.iter().flat_map(|c| &c.words).map(|w| (w.text.clone(), (w.start * 100.0).round() / 100.0)).collect()
    }
    fn texts(lyrics: &Lyrics) -> Vec<String> {
        lyrics.cards.iter().flat_map(|c| &c.words).map(|w| w.text.clone()).collect()
    }

    #[test]
    fn reads_lines_tags_and_repeats() {
        let lyrics = Lyrics::parse("\u{feff}[ti:Lampenlied]\r\n[ar: Die Probe ]\r\n[length:03:05]\r\nohne Zeit\r\n[00:20.5][00:10]Lampe, leuchte!\r\n[00:15:25] \"Lila\" …\r\n[Refrain]\r\n");
        assert_eq!((lyrics.tags.title.as_str(), lyrics.tags.artist.as_str(), lyrics.tags.length), ("Lampenlied", "Die Probe", Some(185.0)));
        assert_eq!(texts(&lyrics), ["LAMPE", "LEUCHTE!", "LILA", "LAMPE", "LEUCHTE!"]);
        assert_eq!(lyrics.lines, 3);
        let first: Vec<f32> = lyrics.cards.iter().filter(|c| c.words[0].text != "LEUCHTE!").map(|c| c.start).collect();
        assert_eq!(first, [10.0, 15.25, 20.5]);
        for (text, wanted) in [("1:2", Some(62.0)), ("01:02.5", Some(62.5)), ("01:02.055", Some(62.055)), ("x:1", None), ("1", None), ("-1:00", None), ("1:00.", None), ("9999:00", None), ("inf:00", None)] {
            assert_eq!(stamp(text), wanted, "{text}");
        }
    }

    #[test]
    fn a_plus_offset_makes_everything_sooner() {
        assert_eq!(Lyrics::parse("[offset:+500]\n[00:10.00]Lampe").cards[0].start, 9.5);
        assert_eq!(Lyrics::parse("[00:10.00]Lampe\n[offset:-250]").cards[0].start, 10.25);
        for odd in ["inf", "NaN", "1e30", "viel"] {
            assert_eq!(Lyrics::parse(&format!("[offset:{odd}]\n[00:10.00]Lampe")).cards[0].start, 10.0, "{odd}");
        }
    }

    #[test]
    fn longer_words_get_more_of_the_line() {
        let lyrics = Lyrics::parse("[00:10.00]So wunderbar hell\n[00:13.00]Ende");
        let at: Vec<f32> = starts(&lyrics).iter().map(|w| w.1).collect();
        assert_eq!(at[0], 10.0);
        assert!(at[2] - at[1] > 2.0 * (at[1] - at[0]), "{at:?}");
        assert!(at[2] < 13.0 && at[3] == 13.0);
        // Before a long instrumental part nobody stretches the words into it.
        let lyrics = Lyrics::parse("[00:10.00]Leise Lampe\n[01:00.00]Ende");
        assert!(lyrics.cards.iter().filter(|c| c.line == 0).all(|c| c.end < 15.0));
        // A line without words ends the one before.
        let lyrics = Lyrics::parse("[00:10.00]Leise Lampe\n[00:11.00]\n[01:00.00]Ende");
        assert_eq!(lyrics.cards.iter().rfind(|c| c.line == 0).unwrap().end, 11.0);
    }

    #[test]
    fn word_stamps_count() {
        let wanted = [("LEISE", 10.0), ("LAMPE", 10.8), ("LILA", 12.0)].map(|(w, t)| (w.to_string(), t));
        for text in ["[00:10.00]<00:10.00>Leise <00:10.80>Lampe <00:12.00>Lila <00:12.50>", "[00:10.00]Leise<00:10.80> Lampe<00:12.00> Lila<00:12.50>"] {
            let lyrics = Lyrics::parse(text);
            assert_eq!(starts(&lyrics), wanted, "{text}");
            assert_eq!(lyrics.cards.last().unwrap().end, 12.5);
        }
        // Repeated: the word stamps move along.
        let lyrics = Lyrics::parse("[00:10.00][00:40.00]<00:10.00>Leise <00:10.80>Lampe");
        assert_eq!(starts(&lyrics)[2..], [("LEISE".to_string(), 40.0), ("LAMPE".to_string(), 40.8)]);
        // In the middle of a word, backwards, or not a stamp at all.
        assert_eq!(texts(&Lyrics::parse("[00:10.00]Lam<00:10.50>pe an <3 los")), ["LAMPE", "AN", "3", "LOS"]);
        let lyrics = Lyrics::parse("[00:10.00]<00:12.00>eins <00:03.00>zwei <99:00.00>drei\n[00:14.00]vier");
        let at: Vec<f32> = starts(&lyrics).iter().map(|w| w.1).collect();
        assert_eq!(at, [12.0, 12.0, 14.0, 14.0]);
    }

    #[test]
    fn short_words_share_a_card_and_long_ones_stand_alone() {
        let lyrics = Lyrics::parse("[00:10.00]Ich und du im Lampenschein\n[00:11.50]Ende");
        let cards: Vec<String> = lyrics.cards.iter().map(|c| c.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(cards, ["ICH UND", "DU IM", "LAMPENSCHEIN", "ENDE"]);
        for pair in lyrics.cards.windows(2) {
            assert!(pair[0].start < pair[1].start && pair[0].end <= pair[1].start);
        }
        // Slow words come one by one.
        assert_eq!(Lyrics::parse("[00:10.00]Ich und du\n[00:13.00]Ende").cards.len(), 4);
    }

    #[test]
    fn shows_the_right_word_wherever_the_song_is() {
        let lyrics = Lyrics::parse("[00:10.00]<00:10.00>Du <00:10.30>da <00:11.00>Lampe<00:12.00>\n[00:30.00]Ende<00:31.00>");
        let word = |at: f32| match lyrics.now(at) {
            Now::Words { card, word, .. } => card.words[word].text.clone(),
            Now::Quiet { left } => format!("{left:?}"),
        };
        // Any order: jumping about in the song is no different from playing it.
        assert_eq!(word(11.5), "LAMPE");
        assert_eq!(word(0.0), "Some(10.0)");
        assert_eq!(word(10.31), "DA");
        assert_eq!(word(10.0), "DU");
        assert_eq!(word(12.4), "LAMPE");
        assert_eq!(word(20.0), "Some(10.0)");
        assert_eq!(word(30.0), "ENDE");
        assert_eq!(word(99.0), "None");
        assert_eq!(word(-5.0), "Some(15.0)");
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(word(odd), "None");
        }
        // Between two lines close together the words stay.
        let lyrics = Lyrics::parse("[00:10.00]Lampe<00:11.00>\n[00:12.00]Ende");
        assert!(matches!(lyrics.now(11.9), Now::Words { index: 0, .. }));
        assert_eq!(Lyrics::default().now(1.0), Now::Quiet { left: None });
    }

    #[test]
    fn broken_and_endless_files_do_no_harm() {
        let long = format!("[00:01.00]{}", "a".repeat(100_000));
        let many_words = format!("[00:01.00]{}", "la ".repeat(50_000));
        let many_lines = "[00:01.00][00:02.00][00:03.00]la\n".repeat(20_000);
        let many_stamps = format!("{}la", "[00:01.00]".repeat(20_000));
        let marks = format!("[00:01.00]{}", "<".repeat(20_000));
        for text in ["", "[", "]", "[]", "[:]", "[00:01.00", "[00:01.00]", "[00:01.00]<", "[00:01.00]<00:02.00>", "[00:01.00]\u{0}\u{7}\u{1b}[31m", "[00:01.00]♪ … --", "\u{0}\u{1}ÿþ", "[99:99.999]Ende", &long, &many_words, &many_lines, &many_stamps, &marks] {
            let lyrics = Lyrics::parse(text);
            assert!(lyrics.cards.len() <= MAX_LINES * MAX_LINE_WORDS && lyrics.lines <= MAX_LINES);
            for card in &lyrics.cards {
                assert!(!card.words.is_empty() && card.start.is_finite() && card.end >= card.start);
                assert!(card.words.iter().all(|w| (1..=MAX_WORD).contains(&w.text.chars().count()) && !w.text.contains(char::is_control)));
            }
            lyrics.now(1.5);
        }
        // Two languages at the same time: the first one counts.
        assert_eq!(texts(&Lyrics::parse("[00:01.00]Lampe\n[00:01.00]Lamp\n[00:03.00]Ende")), ["LAMPE", "ENDE"]);
    }

    #[test]
    fn finds_the_file_for_a_song() {
        let dir = std::env::temp_dir().join(format!("endlaser-lyrics-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let write = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("Die Probe - Lampenlied.lrc", "[00:01.00]eins");
        write("02 Die Probe - Gru\u{308}ne Lampe (Live).LRC", "[00:01.00]zwei");
        write("tief/drin/abc123.lrc", "[ti:Leise Lampe]\n[ar:Die Probe & Gäste]\n[00:01.00]drei");
        write("Die Probe & Gäste - Duett.lrc", "[00:01.00]vier");
        write("Andere - Lampenlied.lrc", "[00:01.00]falsch");
        write("Die Probe - Ohne Zeit.lrc", "nur Text");
        write("Notizen.txt", "[00:01.00]falsch");
        std::fs::write(dir.join("Die Probe - Alt.lrc"), b"[00:01.00]\xfcber").unwrap();
        let folder = LyricsFolder(dir.clone());
        let find = |title: &str, artist: &str| {
            let track = Track { title: title.into(), artist: artist.into(), ..Default::default() };
            folder.find(&track).unwrap().map(|l| texts(&l).join(" "))
        };
        assert_eq!(find("Lampenlied", "Die Probe").as_deref(), Some("EINS"));
        assert_eq!(find("Lampenlied - Remastered 2020", "die probe").as_deref(), Some("EINS"));
        assert_eq!(find("Grüne Lampe (feat. Gäste)", "Die Probe").as_deref(), Some("ZWEI"));
        assert_eq!(find("Leise Lampe", "Die Probe").as_deref(), Some("DREI"));
        assert_eq!(find("Duett", "Die Probe").as_deref(), Some("VIER"));
        assert_eq!(find("Alt", "Die Probe").as_deref(), Some("ÜBER"));
        for (title, artist) in [("Lampenlied", "Niemand"), ("Lampe", "Die Probe"), ("Ohne Zeit", "Die Probe"), ("", ""), ("???", "Die Probe")] {
            assert_eq!(find(title, artist), None, "{title} by {artist}");
        }
        assert!(holds_lyrics(&dir) && !holds_lyrics(&dir.join("nichts")));
        assert!(LyricsFolder(dir.join("nichts")).find(&Track::default()).is_err());
        assert!(read_file(&dir.join("Die Probe - Ohne Zeit.lrc")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
