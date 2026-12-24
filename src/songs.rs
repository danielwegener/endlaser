//! The app's side of the lyrics: watches what Spotify plays, looks up the
//! lyrics, tells the show where in the song we are, and draws the controls.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

use eframe::egui::{self, Color32, RichText};

use crate::font::VectorFont;
use crate::lrclib::Lrclib;
use crate::lyrics::{Lyrics, LyricsFolder, LyricsSource, Sung, read_file};
use crate::now_playing::{Answer, Player, SUPPORTED, Track, Watcher};
use crate::settings::SongSettings;
use crate::show::ShowEngine;

const ORANGE: Color32 = Color32::from_rgb(255, 120, 80);

/// The lyrics for the song that is playing.
#[derive(Default)]
enum Found {
    #[default]
    Nothing,
    Searching(Receiver<Result<Option<Lyrics>, String>>),
    Lyrics(Arc<Lyrics>),
    Problem(String),
}

pub struct Songs {
    /// What the app remembers of this.
    pub settings: SongSettings,
    started: Instant,
    /// Only there while it is switched on.
    watcher: Option<Watcher>,
    player: Player,
    /// The song `found` belongs to.
    track: Option<Track>,
    found: Found,
    /// A file the human dropped, for this one song.
    dropped: Option<(Track, Arc<Lyrics>)>,
    /// What came of the last dropped file.
    note: Option<Result<String, String>>,
    folder_input: String,
    /// Remembers what it was asked, so no song is asked for twice.
    lrclib: Lrclib,
}

impl Songs {
    pub fn new(settings: SongSettings) -> Self {
        let folder_input = settings.folder.clone();
        Self { settings, started: Instant::now(), watcher: None, player: Player::default(), track: None, found: Found::Nothing, dropped: None, note: None, folder_input, lrclib: Lrclib::default() }
    }

    /// Once per picture of the app: hands the show the lyrics and the place
    /// in the song.
    pub fn tick(&mut self, show: &mut ShowEngine) {
        if self.settings.on && SUPPORTED {
            let watcher = self.watcher.get_or_insert_with(Watcher::start);
            if let Some((when, answer)) = watcher.news() {
                self.player.hear(answer, when.duration_since(self.started).as_secs_f64());
            }
        } else if self.watcher.take().is_some() {
            self.player = Player::default();
        }
        self.follow(self.started.elapsed().as_secs_f64(), show);
    }

    fn follow(&mut self, now: f64, show: &mut ShowEngine) {
        if !self.settings.on {
            (self.track, self.found, show.text.song) = (None, Found::Nothing, None);
            return;
        }
        let track = self.player.track(now);
        if track != self.track.as_ref() {
            self.track = track.cloned();
            self.look_up();
        }
        if let Found::Searching(result) = &self.found {
            match result.try_recv() {
                Ok(Ok(Some(lyrics))) => self.found = Found::Lyrics(Arc::new(lyrics)),
                Ok(Ok(None)) => self.found = Found::Nothing,
                Ok(Err(problem)) => self.found = Found::Problem(problem),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.found = Found::Nothing,
            }
        }
        let lyrics = match &self.found {
            Found::Lyrics(lyrics) => lyrics.clone(),
            _ => Arc::default(),
        };
        let at = self.player.position(now).filter(|_| self.player.is_playing(now)).map(|p| p - self.settings.delay);
        show.text.song = Some(Sung { lyrics, at });
    }

    /// Starts looking for the lyrics of the current song.
    fn look_up(&mut self) {
        self.found = Found::Nothing;
        let Some(track) = self.track.clone() else { return };
        if let Some((_, lyrics)) = self.dropped.as_ref().filter(|(t, _)| *t == track) {
            self.found = Found::Lyrics(lyrics.clone());
            return;
        }
        let sources = self.sources();
        if sources.is_empty() {
            return;
        }
        let (send, receive) = channel();
        std::thread::spawn(move || {
            // The first place that has something wins. A place with a problem
            // only matters if no other one has anything.
            let mut outcome = Ok(None);
            for source in sources {
                match source.find(&track) {
                    Ok(Some(lyrics)) => {
                        outcome = Ok(Some(lyrics));
                        break;
                    }
                    Ok(None) => {}
                    Err(problem) => outcome = Err(problem),
                }
            }
            send.send(outcome).ok();
        });
        self.found = Found::Searching(receive);
    }

    /// Where lyrics are looked for, the best place first.
    fn sources(&self) -> Vec<Box<dyn LyricsSource>> {
        let mut sources: Vec<Box<dyn LyricsSource>> = Vec::new();
        let folder = self.settings.folder.trim();
        if !folder.is_empty() {
            sources.push(Box::new(LyricsFolder(PathBuf::from(folder))));
        }
        if self.settings.online {
            sources.push(Box::new(self.lrclib.clone()));
        }
        sources
    }

    pub fn use_folder(&mut self, folder: &str) {
        self.settings.folder = folder.trim().to_string();
        self.folder_input = self.settings.folder.clone();
        self.note = None;
        self.look_up();
    }

    /// An `.lrc` file dropped onto the window: for the song that is playing.
    pub fn drop_file(&mut self, path: &Path) {
        self.note = Some(match (read_file(path), &self.track) {
            (Err(problem), _) => Err(problem),
            (Ok(_), None) => Err("Schalte erst den Songtext ein und spiel das Lied in Spotify. Zieh die Datei dann noch einmal ins Fenster.".into()),
            (Ok(lyrics), Some(track)) => {
                let done = format!("Datei gilt für „{}“, bis du endlaser schließt.", track.title);
                self.dropped = Some((track.clone(), Arc::new(lyrics)));
                Ok(done)
            }
        });
        if matches!(self.note, Some(Ok(_))) {
            self.look_up();
        }
    }

    pub fn controls(&mut self, ui: &mut egui::Ui, show: &mut ShowEngine) {
        ui.label(RichText::new("Songtext (Spotify)").strong());
        if !SUPPORTED {
            ui.small("Auf diesem System kann endlaser Spotify nicht fragen, welches Lied läuft.");
            return;
        }
        if ui.toggle_value(&mut self.settings.on, "Songtext mitlaufen lassen").changed()
            && self.settings.on
            && let Some(i) = show.effect_index("Songtext")
        {
            show.select(i);
        }
        if self.settings.on {
            self.status(ui, show.text.font.as_ref());
            ui.add(egui::Slider::new(&mut self.settings.delay, -SongSettings::MOST_DELAY..=SongSettings::MOST_DELAY).step_by(0.05).suffix(" s").text("Verzögerung"))
                .on_hover_text("Plus: Der Text kommt später, zum Beispiel für Funklautsprecher. Minus: Er kommt früher.");
        }
        if ui.checkbox(&mut self.settings.online, "Songtexte im Internet suchen").changed() {
            self.look_up();
        }
        ui.small("Schickt Titel, Interpret, Album und Länge jedes Liedes, das läuft, an lrclib.net, eine freie Sammlung von Songtexten. Sonst nichts über dich.");
        ui.horizontal(|ui| {
            let load = ui.button("Übernehmen").clicked();
            ui.add(egui::TextEdit::singleline(&mut self.folder_input).hint_text("Ordner mit .lrc-Dateien").desired_width(f32::INFINITY));
            if load {
                self.use_folder(&self.folder_input.clone());
            }
        });
        match &self.note {
            Some(Ok(note)) => {
                ui.small(note);
            }
            Some(Err(problem)) => {
                ui.colored_label(ORANGE, problem);
            }
            None => {}
        }
        ui.small("Eine .lrc-Datei ist ein Songtext mit Zeitangaben. Zieh den Ordner oder eine einzelne Datei ins Fenster. Dateien heißen am besten „Interpret - Titel.lrc“.");
    }

    fn status(&self, ui: &mut egui::Ui, font: Option<&VectorFont>) {
        let now = self.started.elapsed().as_secs_f64();
        let Some(track) = self.player.track(now) else {
            match self.player.trouble() {
                None => ui.small("Frage Spotify … Wenn dein Computer fragt, ob endlaser Spotify steuern darf: Erlaube es. endlaser liest nur, was läuft."),
                Some(Answer::Closed) => ui.small("Spotify ist nicht offen."),
                Some(Answer::Refused) => ui.colored_label(ORANGE, "endlaser darf Spotify nicht fragen. Erlaube es unter Systemeinstellungen → Datenschutz & Sicherheit → „Automation“."),
                Some(Answer::Failed(why)) => ui.colored_label(ORANGE, format!("Spotify lässt sich gerade nicht fragen: {why}")),
                Some(_) => ui.small("In Spotify läuft gerade kein Lied."),
            };
            return;
        };
        let time = |s: f32| format!("{}:{:02}", s as u32 / 60, s as u32 % 60);
        let sign = if self.player.is_playing(now) { "▶" } else { "⏸" };
        let by = if track.artist.is_empty() { String::new() } else { format!(" – {}", track.artist) };
        ui.label(format!("{sign} {}{by}", track.title));
        let place = format!("{} von {}", time(self.player.position(now).unwrap_or(0.0)), time(track.length));
        match &self.found {
            Found::Lyrics(lyrics) => {
                ui.colored_label(Color32::from_rgb(90, 200, 90), format!("Songtext gefunden: {} Zeilen · {place}", lyrics.lines));
                if font.is_some_and(|f| mostly_unknown(lyrics, f)) {
                    ui.colored_label(ORANGE, "Die gewählte Schrift kennt viele dieser Buchstaben nicht. Wähle unter „Text“ eine andere.");
                }
            }
            Found::Searching(_) => {
                ui.small(format!("Suche den Songtext … · {place}"));
            }
            Found::Nothing => {
                ui.colored_label(Color32::YELLOW, format!("Kein Songtext für dieses Lied · {place}"));
            }
            Found::Problem(problem) => {
                ui.colored_label(ORANGE, problem);
            }
        }
    }
}

/// True if the font lacks many of the letters. A look at the start is enough.
fn mostly_unknown(lyrics: &Lyrics, font: &VectorFont) -> bool {
    let letters: Vec<char> = lyrics.cards.iter().flat_map(|c| &c.words).flat_map(|w| w.text.chars()).take(100).collect();
    letters.iter().filter(|&&c| !font.knows(c)).count() * 4 > letters.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::Now;

    fn play(songs: &mut Songs, title: &str, position: f32, playing: bool, now: f64) {
        let track = Track { title: title.into(), artist: "Die Probe".into(), album: String::new(), length: 200.0 };
        songs.player.hear(Answer::Song { track, position, playing }, now);
    }

    /// Follows until the search has come back.
    fn settle(songs: &mut Songs, now: f64, show: &mut ShowEngine) {
        for _ in 0..1000 {
            songs.follow(now, show);
            if !matches!(songs.found, Found::Searching(_)) {
                return songs.follow(now, show);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the search never ended");
    }

    fn word(show: &ShowEngine) -> Option<String> {
        let song = show.text.song.as_ref()?;
        match song.lyrics.now(song.at?) {
            Now::Words { card, word, .. } => Some(card.words[word].text.clone()),
            Now::Quiet { .. } => None,
        }
    }

    /// Invented lines, from the folder to the word on show.
    #[test]
    fn the_words_follow_the_player() {
        let dir = std::env::temp_dir().join(format!("endlaser-songs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Die Probe - Eins.lrc"), "[00:10.00]Lampe\n[00:12.00]Nebel\n[01:00.00]Ende").unwrap();
        let mut show = ShowEngine::default();
        let mut songs = Songs::new(SongSettings { on: true, folder: dir.display().to_string(), ..Default::default() });
        songs.follow(0.0, &mut show);
        assert!(show.text.song.as_ref().is_some_and(|s| s.at.is_none() && s.lyrics.is_empty()));

        play(&mut songs, "Eins", 10.5, true, 1.0);
        settle(&mut songs, 1.0, &mut show);
        assert_eq!(word(&show).as_deref(), Some("LAMPE"));
        songs.follow(3.0, &mut show);
        assert_eq!(word(&show).as_deref(), Some("NEBEL"), "on its own, between two answers");
        // Later words, and the other way round.
        songs.settings.delay = 1.0;
        songs.follow(3.0, &mut show);
        assert_eq!(word(&show).as_deref(), Some("LAMPE"));
        songs.settings.delay = 0.0;
        // A jump in the song, then a pause.
        play(&mut songs, "Eins", 60.2, true, 4.0);
        songs.follow(4.0, &mut show);
        assert_eq!(word(&show).as_deref(), Some("ENDE"));
        play(&mut songs, "Eins", 10.2, false, 5.0);
        songs.follow(6.0, &mut show);
        assert!(show.text.song.as_ref().is_some_and(|s| s.at.is_none()));

        // The next song has no file: nothing of the old one stays.
        play(&mut songs, "Zwei", 10.5, true, 7.0);
        settle(&mut songs, 7.0, &mut show);
        assert!(word(&show).is_none() && show.text.song.as_ref().unwrap().lyrics.is_empty());
        // One dropped by hand counts for this song, and only for this one.
        let file = dir.join("egal.lrc");
        std::fs::write(&file, "[00:10.00]Kabel").unwrap();
        songs.drop_file(&file);
        songs.follow(7.0, &mut show);
        assert_eq!(word(&show).as_deref(), Some("KABEL"));
        play(&mut songs, "Eins", 10.5, true, 8.0);
        settle(&mut songs, 8.0, &mut show);
        assert_eq!(word(&show).as_deref(), Some("LAMPE"));
        play(&mut songs, "Zwei", 10.5, true, 9.0);
        settle(&mut songs, 9.0, &mut show);
        assert_eq!(word(&show).as_deref(), Some("KABEL"));

        songs.settings.on = false;
        songs.follow(9.0, &mut show);
        assert!(show.text.song.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_internet_is_asked_only_when_switched_on() {
        let sources = |settings: SongSettings| Songs::new(settings).sources().len();
        assert_eq!(sources(SongSettings::default()), 0);
        assert_eq!(sources(SongSettings { on: true, folder: "a".into(), ..Default::default() }), 1);
        assert_eq!(sources(SongSettings { on: true, online: true, ..Default::default() }), 1);
    }

    #[test]
    fn says_what_is_wrong() {
        let mut show = ShowEngine::default();
        let mut songs = Songs::new(SongSettings { on: true, folder: "/gibt/es/nicht".into(), ..Default::default() });
        play(&mut songs, "Eins", 1.0, true, 0.0);
        settle(&mut songs, 0.0, &mut show);
        assert!(matches!(songs.found, Found::Problem(_)));
        songs.drop_file(Path::new("/gibt/es/nicht.lrc"));
        assert!(matches!(songs.note, Some(Err(_))));
    }
}
