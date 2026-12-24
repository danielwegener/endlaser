//! Which song Spotify is playing, and where in the song it is.
//!
//! Spotify is asked about once a second, on a thread of its own, through what
//! the system offers for that: AppleScript on a Mac, the media session on
//! Windows. In between, `Player` estimates the position. Nothing here starts
//! Spotify, controls it, needs a login or uses the network.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// Whether this system has a way to ask.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Longest title, artist or album that is kept.
const MAX_NAME: usize = 300;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// In seconds. 0 if unknown.
    pub length: f32,
}

/// What came back when Spotify was asked.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Song { track: Track, position: f32, playing: bool },
    /// Open, but no song is chosen.
    Idle,
    /// Spotify is not open, or not installed.
    Closed,
    /// The human has not allowed endlaser to ask Spotify.
    Refused,
    Failed(String),
}

/// Two answers this close to the estimate are the same playback; further
/// apart, someone has jumped within the song.
const JUMP: f32 = 0.4;
/// So long without a proper answer, in seconds, and the song counts as gone.
const LOST: f64 = 15.0;

/// Follows the answers and knows the position at any moment. All times are
/// seconds on one clock of the caller's choice.
#[derive(Default)]
pub struct Player {
    song: Option<Playing>,
    /// The last answer, if it was not a song.
    trouble: Option<Answer>,
}

struct Playing {
    track: Track,
    playing: bool,
    position: f32,
    at: f64,
}

impl Playing {
    fn position(&self, now: f64) -> f32 {
        let since = if self.playing { (now - self.at).max(0.0) as f32 } else { 0.0 };
        let end = if self.track.length > 0.0 { self.track.length } else { f32::MAX };
        (self.position + since).clamp(0.0, end)
    }
}

impl Player {
    pub fn hear(&mut self, answer: Answer, now: f64) {
        match answer {
            Answer::Song { track, position, playing } => {
                let mut position = if position.is_finite() { position.max(0.0) } else { 0.0 };
                if let Some(old) = self.song.as_ref().filter(|s| s.playing && playing && s.track == track) {
                    // Every answer is a little late, each by another bit.
                    // Following only part of the way evens that out.
                    let expected = old.position(now);
                    if (position - expected).abs() < JUMP {
                        position = expected + 0.25 * (position - expected);
                    }
                }
                self.song = Some(Playing { track, playing, position, at: now });
                self.trouble = None;
            }
            // One answer that got lost does not stop the song.
            Answer::Failed(_) if self.track(now).is_some() => {}
            other => {
                self.song = None;
                self.trouble = Some(other);
            }
        }
    }

    fn song(&self, now: f64) -> Option<&Playing> {
        self.song.as_ref().filter(|s| now - s.at < LOST)
    }

    pub fn track(&self, now: f64) -> Option<&Track> {
        self.song(now).map(|s| &s.track)
    }

    pub fn is_playing(&self, now: f64) -> bool {
        self.song(now).is_some_and(|s| s.playing)
    }

    /// Seconds into the song.
    pub fn position(&self, now: f64) -> Option<f32> {
        self.song(now).map(|s| s.position(now))
    }

    /// Why there is no song. None if there is one, or no answer yet.
    pub fn trouble(&self) -> Option<&Answer> {
        self.trouble.as_ref()
    }
}

/// Asks Spotify again and again until it is dropped.
pub struct Watcher {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    /// Only the newest answer counts.
    latest: Mutex<Option<(Instant, Answer)>>,
    stop: AtomicBool,
}

impl Watcher {
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        std::thread::spawn(move || {
            // The first time, the system may ask the human whether this is
            // allowed, and the answer waits for that.
            let mut patience = Duration::from_secs(120);
            while !theirs.stop.load(Ordering::Relaxed) {
                let answer = system::ask(patience, &theirs.stop);
                let pause = match answer {
                    Answer::Song { .. } | Answer::Idle => {
                        patience = Duration::from_secs(5);
                        1000
                    }
                    _ => 3000,
                };
                *theirs.latest.lock() = Some((Instant::now(), answer));
                for _ in 0..pause / 50 {
                    if theirs.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        Self { shared }
    }

    /// The newest answer and when it came, if there is one since the last call.
    pub fn news(&self) -> Option<(Instant, Answer)> {
        self.shared.latest.lock().take()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// A name as it may be shown: no control characters, not endless.
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
fn name(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>().trim().to_string()
}

#[cfg(any(test, target_os = "macos"))]
mod script {
    use super::{Answer, Track, name};

    /// Fixed text, nothing is ever put into it. Asking whether Spotify is
    /// running does not start it. The position comes last, so it is as fresh
    /// as possible, and in whole milliseconds, because numbers with a decimal
    /// point look different from country to country.
    pub const ASK: &str = r#"
set sep to character id 31
if application id "com.spotify.client" is running then
    tell application id "com.spotify.client"
        set s to player state as text
        if s is "stopped" then return s
        set t to current track
        return s & sep & (name of t) & sep & (artist of t) & sep & (album of t) & sep & (duration of t) & sep & ((player position * 1000) as integer)
    end tell
end if
return "closed"
"#;

    /// Makes sense of what the script printed.
    pub fn read(out: &str, err: &str) -> Answer {
        let out = out.strip_suffix('\n').unwrap_or(out);
        let fields: Vec<&str> = out.split('\u{1f}').collect();
        match fields[..] {
            [state, title, artist, album, length, position] => {
                let number = |text: &str| text.trim().parse::<f32>().ok().filter(|n| n.is_finite() && *n >= 0.0);
                let Some(position) = number(position) else { return Answer::Failed("Spotify nennt keine Stelle im Lied".into()) };
                // Spotify's dictionary says seconds, but it is milliseconds.
                // No song has 10,000 seconds, and none has only 10.
                let length = number(length).map_or(0.0, |n| if n >= 10_000.0 { n / 1000.0 } else { n });
                Answer::Song { track: Track { title: name(title), artist: name(artist), album: name(album), length }, position: position / 1000.0, playing: state == "playing" }
            }
            ["stopped"] => Answer::Idle,
            ["closed"] => Answer::Closed,
            // Error numbers of AppleScript: not allowed; not installed; just closed.
            _ if err.contains("-1743") => Answer::Refused,
            _ if ["(-1728)", "(-600)", "(-609)"].iter().any(|n| err.contains(n)) => Answer::Closed,
            _ => Answer::Failed(name(err)),
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::{Answer, script};

    pub fn ask(patience: Duration, stop: &AtomicBool) -> Answer {
        let child = Command::new("/usr/bin/osascript").args(["-e", script::ASK]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(e) => return Answer::Failed(e.to_string()),
        };
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() < patience && !stop.load(Ordering::Relaxed) => std::thread::sleep(Duration::from_millis(10)),
                _ => {
                    child.kill().ok();
                    child.wait().ok();
                    return Answer::Failed("Spotify antwortet nicht".into());
                }
            }
        }
        let read = |from: Option<&mut dyn Read>| {
            let mut bytes = Vec::new();
            if let Some(from) = from {
                from.take(100_000).read_to_end(&mut bytes).ok();
            }
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let out = read(child.stdout.as_mut().map(|s| s as &mut dyn Read));
        let err = read(child.stderr.as_mut().map(|s| s as &mut dyn Read));
        script::read(&out, &err)
    }
}

/// The media session of Windows: what the volume overlay shows, too.
#[cfg(target_os = "windows")]
mod system {
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Sessions, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status};

    use super::{Answer, Track, name};

    /// Windows counts time in steps of 100 ns, from the year 1601.
    const STEPS: f64 = 1e7;
    const FROM_1601_TO_1970: f64 = 11_644_473_600.0;

    pub fn ask(_patience: Duration, _stop: &AtomicBool) -> Answer {
        look().unwrap_or_else(|e| Answer::Failed(name(&e.message())))
    }

    fn look() -> windows::core::Result<Answer> {
        for session in Sessions::RequestAsync()?.join()?.GetSessions()? {
            if !session.SourceAppUserModelId()?.to_string().to_lowercase().contains("spotify") {
                continue;
            }
            let status = session.GetPlaybackInfo()?.PlaybackStatus()?;
            if status != Status::Playing && status != Status::Paused {
                return Ok(Answer::Idle);
            }
            let song = session.TryGetMediaPropertiesAsync()?.join()?;
            let times = session.GetTimelineProperties()?;
            let length = (times.EndTime()?.Duration as f64 / STEPS) as f32;
            let mut position = times.Position()?.Duration as f64 / STEPS;
            let playing = status == Status::Playing;
            if playing {
                // The position is from the last time Spotify reported it.
                let reported = times.LastUpdatedTime()?.UniversalTime as f64 / STEPS - FROM_1601_TO_1970;
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64());
                if reported > 0.0 {
                    position += (now - reported).max(0.0);
                }
            }
            let track = Track { title: name(&song.Title()?.to_string()), artist: name(&song.Artist()?.to_string()), album: name(&song.AlbumTitle()?.to_string()), length };
            return Ok(Answer::Song { track, position: position as f32, playing });
        }
        Ok(Answer::Closed)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod system {
    pub fn ask(_: std::time::Duration, _: &std::sync::atomic::AtomicBool) -> super::Answer {
        super::Answer::Failed("Auf diesem System lässt sich Spotify nicht fragen".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, position: f32, playing: bool) -> Answer {
        Answer::Song { track: Track { title: title.into(), artist: "Die Probe".into(), album: String::new(), length: 100.0 }, position, playing }
    }

    #[test]
    fn reads_what_the_script_prints() {
        let Answer::Song { track, position, playing } = script::read("playing\u{1f}Lied, \"eins\"\n\u{1f}Die Probe\u{1f}Album\u{1f}179186\u{1f}89388\n", "") else { panic!("a song") };
        assert_eq!((track.title.as_str(), track.artist.as_str(), track.album.as_str()), ("Lied, \"eins\"", "Die Probe", "Album"));
        assert_eq!((track.length, position, playing), (179.186, 89.388, true));
        let length = |text: &str| match script::read(&format!("paused\u{1f}a\u{1f}b\u{1f}c\u{1f}{text}\u{1f}0"), "") {
            Answer::Song { track, playing: false, .. } => track.length,
            other => panic!("{other:?}"),
        };
        assert_eq!((length("200"), length("200000"), length("?"), length("-1"), length("inf")), (200.0, 200.0, 0.0, 0.0, 0.0));

        assert_eq!(script::read("stopped\n", ""), Answer::Idle);
        assert_eq!(script::read("closed\n", ""), Answer::Closed);
        assert_eq!(script::read("", "execution error: Not authorized to send Apple events to Spotify. (-1743)"), Answer::Refused);
        assert_eq!(script::read("", "script error: Can’t get application id \"com.spotify.client\". (-1728)"), Answer::Closed);
        for odd in ["", "\u{1f}\u{1f}", "playing\u{1f}a\u{1f}b\u{1f}c\u{1f}1\u{1f}NaN", "playing\u{1f}a\u{1f}b\u{1f}c\u{1f}1\u{1f}2\u{1f}3"] {
            assert!(matches!(script::read(odd, "?"), Answer::Failed(_)), "{odd:?}");
        }
        let Answer::Song { track, .. } = script::read(&format!("playing\u{1f}{}\u{1f}b\u{1f}c\u{1f}1\u{1f}2", "x".repeat(9999)), "") else { panic!("a song") };
        assert_eq!(track.title.len(), MAX_NAME);
    }

    #[test]
    fn the_position_runs_on_between_the_answers() {
        let mut player = Player::default();
        assert!(player.position(0.0).is_none() && player.track(0.0).is_none());
        player.hear(song("Eins", 10.0, true), 5.0);
        assert_eq!(player.position(5.5), Some(10.5));
        // An answer that is a little off only pulls a little.
        player.hear(song("Eins", 10.8, true), 6.0);
        let there = player.position(6.0).unwrap();
        assert!((10.9..11.0).contains(&there), "{there}");
        // It never runs past the end of the song.
        player.hear(song("Eins", 99.5, true), 7.0);
        assert_eq!(player.position(9.0), Some(100.0));
    }

    #[test]
    fn follows_jumps_pauses_and_the_next_song() {
        let mut player = Player::default();
        player.hear(song("Eins", 10.0, true), 0.0);
        player.hear(song("Eins", 60.0, true), 1.0);
        assert_eq!(player.position(1.0), Some(60.0), "a jump forward");
        player.hear(song("Eins", 3.0, true), 2.0);
        assert_eq!(player.position(2.0), Some(3.0), "and back");
        player.hear(song("Eins", 4.2, false), 3.0);
        assert!(!player.is_playing(3.0));
        assert_eq!(player.position(9.0), Some(4.2), "a pause stands still");
        player.hear(song("Eins", 4.2, true), 10.0);
        assert_eq!(player.position(11.0), Some(5.2));
        player.hear(song("Zwei", 5.5, true), 11.0);
        assert_eq!((player.track(11.0).unwrap().title.as_str(), player.position(11.0)), ("Zwei", Some(5.5)));
    }

    #[test]
    fn a_lost_answer_does_not_stop_the_song_but_a_closed_player_does() {
        let mut player = Player::default();
        player.hear(song("Eins", 10.0, true), 0.0);
        player.hear(Answer::Failed("?".into()), 2.0);
        assert_eq!(player.position(3.0), Some(13.0));
        assert!(player.position(20.0).is_none(), "gone after a while");
        player.hear(Answer::Failed("?".into()), 20.0);
        assert!(matches!(player.trouble(), Some(Answer::Failed(_))));
        player.hear(song("Eins", f32::NAN, true), 21.0);
        assert_eq!(player.position(21.0), Some(0.0));
        assert!(player.trouble().is_none());
        player.hear(Answer::Closed, 22.0);
        assert!(player.track(22.0).is_none());
        assert_eq!(player.trouble(), Some(&Answer::Closed));
    }
}
