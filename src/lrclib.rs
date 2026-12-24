//! Fetches lyrics with time stamps from LRCLIB (<https://lrclib.net>), a free
//! collection that needs no account. Off until the human switches it on.
//!
//! Besides the laser output this is the only file that may use the network,
//! and only for this (AGENTS.md, Rule 1; a test in `guard.rs` checks it):
//!
//! - It talks to one address, encrypted and with the certificate checked. It
//!   follows no redirects.
//! - Title, artist, album and length of the song are sent, and the name and
//!   version of this program. Nothing else.
//! - What comes back is foreign text. It is limited in size, read as lyrics
//!   like any other file, kept in memory and never written to disk.
//! - One request per song, one at a time, and a pause after every fault.

use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::lyrics::{Lyrics, LyricsSource};
use crate::now_playing::Track;

const ADDRESS: &str = "https://lrclib.net/api/get";
const PROGRAM: &str = concat!("endlaser/", env!("CARGO_PKG_VERSION"));
/// For the whole request, from looking up the address to the last byte.
const PATIENCE: Duration = Duration::from_secs(10);
/// Largest answer that is read, in bytes.
const MAX_ANSWER: u64 = 1_000_000;
/// After a fault nothing is asked for this long. The service can ask for
/// more, up to the second value.
const PAUSE: Duration = Duration::from_secs(60);
const LONGEST_PAUSE: Duration = Duration::from_secs(3600);
/// So many songs are remembered, also those without lyrics.
const MAX_SONGS: usize = 200;

/// What came back.
pub(crate) struct Reply {
    pub status: u16,
    /// For how long the service does not want to be asked, in seconds.
    pub retry_after: Option<u64>,
    pub body: Vec<u8>,
}

type Ask = Box<dyn Fn(&Track) -> Result<Reply, String> + Send>;

/// Cheap to clone; all clones share what they know.
#[derive(Clone)]
pub struct Lrclib {
    shared: Arc<Mutex<Shared>>,
}

struct Shared {
    ask: Ask,
    /// Songs that have been asked for, oldest first. None: LRCLIB has nothing.
    known: Vec<(Track, Option<Lyrics>)>,
    /// Nothing is asked before this.
    pause_until: Option<Instant>,
}

impl Default for Lrclib {
    fn default() -> Self {
        let agent = agent();
        Self::asking(Box::new(move |track| fetch(&agent, track)))
    }
}

impl Lrclib {
    fn asking(ask: Ask) -> Self {
        Self { shared: Arc::new(Mutex::new(Shared { ask, known: Vec::new(), pause_until: None })) }
    }

    fn find_at(&self, track: &Track, now: impl Fn() -> Instant) -> Result<Option<Lyrics>, String> {
        // An advertisement or a file of one's own, nothing to look for.
        if track.title.is_empty() || track.artist.is_empty() {
            return Ok(None);
        }
        // Held during the request: one at a time.
        let mut shared = self.shared.lock();
        if let Some((_, lyrics)) = shared.known.iter().find(|(t, _)| t == track) {
            return Ok(lyrics.clone());
        }
        if shared.pause_until.is_some_and(|until| now() < until) {
            return Err("LRCLIB war gerade nicht erreichbar. endlaser fragt beim nächsten Lied nach einer Pause wieder.".into());
        }
        let (problem, pause) = match (shared.ask)(track) {
            Ok(reply) => match read_reply(&reply) {
                Ok(lyrics) => {
                    if shared.known.len() >= MAX_SONGS {
                        shared.known.remove(0);
                    }
                    shared.known.push((track.clone(), lyrics.clone()));
                    return Ok(lyrics);
                }
                Err(problem) => (problem, reply.retry_after.map_or(PAUSE, Duration::from_secs)),
            },
            Err(problem) => (problem, PAUSE),
        };
        shared.pause_until = Some(now() + pause.clamp(PAUSE, LONGEST_PAUSE));
        Err(problem)
    }
}

impl LyricsSource for Lrclib {
    fn find(&self, track: &Track) -> Result<Option<Lyrics>, String> {
        self.find_at(track, Instant::now)
    }
}

fn agent() -> Agent {
    // The certificates the computer itself trusts.
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(PATIENCE))
        .user_agent(PROGRAM)
        .tls_config(tls)
        .build()
        .into()
}

/// All that is sent about a song.
fn question(track: &Track) -> Vec<(&'static str, String)> {
    let mut asked = vec![("track_name", track.title.clone()), ("artist_name", track.artist.clone())];
    if !track.album.is_empty() {
        asked.push(("album_name", track.album.clone()));
    }
    // LRCLIB takes nothing longer than an hour.
    if (1.0..=3600.0).contains(&track.length) {
        asked.push(("duration", format!("{:.0}", track.length)));
    }
    asked
}

fn fetch(agent: &Agent, track: &Track) -> Result<Reply, String> {
    let unreachable = |_| "LRCLIB ist nicht erreichbar.".to_string();
    let mut answer = agent.get(ADDRESS).query_pairs(question(track)).call().map_err(unreachable)?;
    let retry_after = answer.headers().get("retry-after").and_then(|v| v.to_str().ok()?.trim().parse().ok());
    let status = answer.status().as_u16();
    // Only an answer with lyrics is worth reading.
    let body = if status == 200 { answer.body_mut().with_config().limit(MAX_ANSWER).read_to_vec().map_err(|_| "Die Antwort von LRCLIB war unbrauchbar.".to_string())? } else { Vec::new() };
    Ok(Reply { status, retry_after, body })
}

/// Makes sense of an answer, or not. None: there are no lyrics with stamps.
pub(crate) fn read_reply(reply: &Reply) -> Result<Option<Lyrics>, String> {
    match reply.status {
        200 => {}
        404 => return Ok(None),
        429 | 503 => return Err("LRCLIB hat gerade zu viel zu tun.".into()),
        other => return Err(format!("LRCLIB antwortet mit einem Fehler ({other}).")),
    }
    if reply.body.len() as u64 > MAX_ANSWER {
        return Err("Die Antwort von LRCLIB war zu groß.".into());
    }
    let answer: serde_json::Value = serde_json::from_slice(&reply.body).map_err(|_| "Die Antwort von LRCLIB war unbrauchbar.".to_string())?;
    let lyrics = answer.get("syncedLyrics").and_then(|v| v.as_str()).map(Lyrics::parse);
    Ok(lyrics.filter(|l| !l.is_empty()))
}

/// Made-up answers only; no test uses the network.
#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    fn song(title: &str) -> Track {
        Track { title: title.into(), artist: "Die Probe".into(), album: "Licht & Nebel".into(), length: 185.4 }
    }

    fn reply(status: u16, body: &str) -> Reply {
        Reply { status, retry_after: None, body: body.into() }
    }

    const GOOD: &str = r#"{"id":1,"trackName":"Eins","plainLyrics":"Lampe","syncedLyrics":"[00:01.00]Lampe\n[00:02.00]Nebel"}"#;

    #[test]
    fn only_the_song_is_sent_and_only_to_one_place() {
        let pairs = question(&song("Eins"));
        assert_eq!(pairs, [("track_name", "Eins".into()), ("artist_name", "Die Probe".into()), ("album_name", "Licht & Nebel".into()), ("duration", "185".to_string())]);
        for length in [0.0, -1.0, f32::NAN, f32::INFINITY, 9999.0] {
            assert!(question(&Track { length, ..song("Eins") }).iter().all(|p| p.0 != "duration"));
        }
        assert!(ADDRESS.starts_with("https://lrclib.net/"));
        assert_eq!(PROGRAM, format!("endlaser/{}", env!("CARGO_PKG_VERSION")));
        let agent = agent();
        let config = agent.config();
        assert!(config.https_only() && config.proxy().is_none() && config.max_redirects() == 0 && !config.tls_config().disable_verification());
        assert_eq!(config.timeouts().global, Some(PATIENCE));
    }

    #[test]
    fn reads_answers_and_survives_bad_ones() {
        let found = read_reply(&reply(200, GOOD)).unwrap().unwrap();
        assert_eq!((found.lines, found.cards[0].words[0].text.as_str()), (2, "LAMPE"));
        for nothing in [r#"{"syncedLyrics":null,"instrumental":true}"#, r#"{"syncedLyrics":"ohne Zeit"}"#, r#"{"syncedLyrics":7}"#, "{}", "[]", "null"] {
            assert_eq!(read_reply(&reply(200, nothing)), Ok(None), "{nothing}");
        }
        assert_eq!(read_reply(&reply(404, "")), Ok(None));
        let deep = "[".repeat(200_000);
        for (status, body) in [(200, ""), (200, "<html>"), (200, &GOOD[..60]), (200, deep.as_str()), (200, "\u{0}\u{7}"), (301, ""), (302, GOOD), (400, ""), (429, ""), (500, GOOD), (503, "")] {
            assert!(read_reply(&reply(status, body)).is_err(), "{status}");
        }
        assert!(read_reply(&reply(200, &" ".repeat(MAX_ANSWER as usize + 1))).is_err());
        assert!(read_reply(&Reply { status: 200, retry_after: None, body: vec![0xff; 100] }).is_err());
    }

    /// A service that counts how often it is asked.
    fn service(answer: fn(&Track) -> Result<Reply, String>) -> (Lrclib, Arc<AtomicU32>) {
        let asked = Arc::new(AtomicU32::new(0));
        let count = asked.clone();
        let ask = move |track: &Track| {
            count.fetch_add(1, Ordering::Relaxed);
            answer(track)
        };
        (Lrclib::asking(Box::new(ask)), asked)
    }

    #[test]
    fn every_song_is_asked_for_once() {
        let (lrclib, asked) = service(|t| Ok(if t.title == "Eins" { reply(200, GOOD) } else { reply(404, "") }));
        for _ in 0..3 {
            assert!(lrclib.clone().find(&song("Eins")).unwrap().is_some());
            assert!(lrclib.find(&song("Zwei")).unwrap().is_none());
        }
        assert_eq!(asked.load(Ordering::Relaxed), 2);
        for nameless in [Track::default(), Track { artist: String::new(), ..song("Werbung") }] {
            assert_eq!(lrclib.find(&nameless), Ok(None));
        }
        assert_eq!(asked.load(Ordering::Relaxed), 2);
        for i in 0..2 * MAX_SONGS {
            lrclib.find(&song(&i.to_string())).unwrap();
        }
        assert!(lrclib.shared.lock().known.len() <= MAX_SONGS);
    }

    #[test]
    fn after_a_fault_it_waits() {
        let start = Instant::now();
        let after = |seconds: u64| move || start + Duration::from_secs(seconds);
        let (lrclib, asked) = service(|_| Err("weg".into()));
        assert_eq!(lrclib.find_at(&song("Eins"), after(0)), Err("weg".into()));
        assert!(lrclib.find_at(&song("Zwei"), after(59)).is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert!(lrclib.find_at(&song("Zwei"), after(61)).is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 2);

        // The service says how long, within reason.
        let (lrclib, asked) = service(|t| Ok(Reply { retry_after: Some(if t.title == "Eins" { 300 } else { u64::MAX }), ..reply(429, "") }));
        assert!(lrclib.find_at(&song("Eins"), after(0)).is_err());
        assert!(lrclib.find_at(&song("Zwei"), after(299)).is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert!(lrclib.find_at(&song("Zwei"), after(301)).is_err());
        assert!(lrclib.find_at(&song("Drei"), after(301 + 3601)).is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 3);
    }
}
