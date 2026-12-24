//! What the app remembers between starts, apart from the safety zone.
//! A missing or unreadable file simply means the defaults.

use std::path::Path;

use crate::lasers::{LaserSetup, MAX_LASERS, Orchestra, Size};
use crate::safety::{DeviceId, LaserId};

/// A laser as the settings remember it.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredLaser {
    /// Its zone is stored under this id.
    pub id: LaserId,
    /// The real laser it stands for.
    pub device: Option<DeviceId>,
    pub setup: LaserSetup,
}

/// The lyrics that run along with Spotify.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SongSettings {
    pub on: bool,
    /// Look for lyrics at LRCLIB on the internet.
    pub online: bool,
    /// How much later the words come, in seconds.
    pub delay: f32,
    /// The folder with the lyrics files. Empty: none.
    pub folder: String,
}

impl SongSettings {
    pub const MOST_DELAY: f32 = 3.0;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Show the greeting when the app starts.
    pub splash: bool,
    /// Never empty. No id and no device is there twice.
    pub lasers: Vec<StoredLaser>,
    pub orchestra: Orchestra,
    pub songs: SongSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self { splash: true, lasers: vec![StoredLaser { id: LaserId::first(), device: None, setup: LaserSetup::new("Laser 1", Size::Large, 0.0) }], orchestra: Orchestra::default(), songs: SongSettings::default() }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        let mut settings = Self::default();
        let mut lasers: Vec<StoredLaser> = Vec::new();
        for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
            match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                Some(("splash", value)) => settings.splash = value != "off",
                Some(("orchestra", value)) => settings.orchestra = Orchestra::from_line(value),
                Some(("lyrics", value)) => settings.songs.on = value == "on",
                Some(("lyrics_online", value)) => settings.songs.online = value == "on",
                Some(("lyrics_delay", value)) => {
                    let most = SongSettings::MOST_DELAY;
                    settings.songs.delay = value.parse().ok().filter(|d: &f32| d.is_finite()).unwrap_or(0.0).clamp(-most, most);
                }
                Some(("lyrics_folder", value)) => settings.songs.folder = value.to_string(),
                Some(("laser", value)) if lasers.len() < MAX_LASERS => {
                    // The name comes last and may hold anything.
                    let entry = |key: &str| value.split("name=").next()?.split_whitespace().find_map(|v| v.strip_prefix(key));
                    let id = match entry("id=").and_then(LaserId::parse) {
                        _ if lasers.is_empty() => LaserId::first(),
                        Some(id) if lasers.iter().all(|l| l.id != id) => id,
                        // None, or one that is taken: a new laser, so its
                        // zone has to be approved again.
                        _ => LaserId::fresh(),
                    };
                    let device = entry("device=").and_then(DeviceId::parse).filter(|&d| lasers.iter().all(|l| l.device != Some(d)));
                    lasers.push(StoredLaser { id, device, setup: LaserSetup::from_line(value) });
                }
                _ => {}
            }
        }
        if !lasers.is_empty() {
            settings.lasers = lasers;
        }
        settings
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = format!("splash={}\norchestra={}\n", if self.splash { "on" } else { "off" }, self.orchestra.to_line());
        // A line break in the folder's name would start another setting.
        let folder = if self.songs.folder.contains(char::is_control) { "" } else { &self.songs.folder };
        let word = |on: bool| if on { "on" } else { "off" };
        text += &format!("lyrics={}\nlyrics_online={}\nlyrics_delay={}\nlyrics_folder={folder}\n", word(self.songs.on), word(self.songs.online), self.songs.delay);
        for laser in &self.lasers {
            let device = laser.device.map_or(String::new(), |d| format!("device={d} "));
            text += &format!("laser=id={} {device}{}\n", laser.id.text(), laser.setup.to_line());
        }
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lasers::Mode;

    #[test]
    fn the_greeting_comes_first_and_stays_off_once_switched_off() {
        let dir = std::env::temp_dir().join(format!("endlaser-settings-{}", std::process::id()));
        let path = dir.join("settings.txt");
        assert!(Settings::load(&path).splash, "first start: no file yet");
        Settings { splash: false, ..Default::default() }.save(&path).unwrap();
        assert!(!Settings::load(&path).splash);
        Settings::default().save(&path).unwrap();
        assert!(Settings::load(&path).splash);
        std::fs::write(&path, "\u{0}garbage").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        // A file from before there were several lasers.
        std::fs::write(&path, "splash=off\n").unwrap();
        assert_eq!(Settings::load(&path), Settings { splash: false, ..Default::default() });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lasers_and_their_calibration_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("endlaser-settings-lasers-{}", std::process::id()));
        let path = dir.join("settings.txt");
        let mut settings = Settings::default();
        settings.orchestra.mode = Mode::Wide;
        let device = DeviceId::parse("0A1B2C3D4E5F");
        settings.lasers.push(StoredLaser { id: LaserId::fresh(), device, setup: LaserSetup::new("Klein, id=1", Size::Small, 1.0) });
        settings.lasers[1].setup.calibration.turn = 7.5;
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);

        // Ids that are missing, taken or nonsense never lead to the zone of
        // another laser.
        std::fs::write(&path, "laser=id=ab name=a\nlaser=id=1 name=b\nlaser=id=cd name=c\nlaser=id=cd name=d\nlaser=id=../1 name=e\nlaser=name=f\n").unwrap();
        let ids: Vec<LaserId> = Settings::load(&path).lasers.into_iter().map(|l| l.id).collect();
        assert_eq!((ids.len(), &ids[0], ids[2].text()), (6, &LaserId::first(), "cd"));
        for (i, id) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(id), "{ids:?}");
        }
        // Nor do two lasers ever get the same device.
        std::fs::write(&path, "laser=device=0A1B2C3D4E5F name=a\nlaser=device=0a1b2c3d4e5f name=b\nlaser=device=000000000000 name=c\nlaser=name=device=112233445566\n").unwrap();
        let devices: Vec<_> = Settings::load(&path).lasers.into_iter().map(|l| l.device).collect();
        assert_eq!(devices, [device, None, None, None]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_lyrics_are_off_at_first_and_remembered_after_that() {
        let dir = std::env::temp_dir().join(format!("endlaser-settings-lyrics-{}", std::process::id()));
        let path = dir.join("settings.txt");
        let first = Settings::load(&path).songs;
        assert!(!first.on && !first.online);
        let songs = SongSettings { on: true, online: true, delay: -0.35, folder: "/Musik/Texte = neu".into() };
        let settings = Settings { songs, ..Default::default() };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        for (text, delay) in [("99", 3.0), ("NaN", 0.0), ("-inf", 0.0), ("viel", 0.0)] {
            std::fs::write(&path, format!("lyrics_delay={text}\n")).unwrap();
            assert_eq!(Settings::load(&path).songs.delay, delay);
        }
        // A strange folder name cannot smuggle in another setting.
        Settings { songs: SongSettings { folder: "a\nsplash=off".into(), ..Default::default() }, ..Default::default() }.save(&path).unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
