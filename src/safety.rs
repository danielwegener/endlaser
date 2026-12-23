//! The last stage before any output: it can only remove light, never add it.
//!
//! RULE NUMBER ONE of this project: no light leaves the configured zone.
//! This is a safety file: an agent changes it only if the human has
//! explicitly said yes beforehand (see AGENTS.md).
//!
//! How the rule is kept:
//! - One door. The only way to get a `SafeFrame` is `SafetyStage::apply`, and
//!   outputs take nothing but a `SafeFrame`. Effects, overrides and whatever
//!   comes later produce strokes or points; none of them can reach an output
//!   without passing here.
//! - The zone cannot be switched off. There is always one, and every point
//!   that leaves this stage, lit or dark, lies inside it.
//! - The zone changes only through `change_zone`, which wants three things
//!   from a human at once: blackout on, a typed phrase, and a ticked check of
//!   the new area. It is stored outside the repository, per computer.
//! - Every laser has a zone of its own. A zone file and a human's request both
//!   name the laser they are for; a stage takes neither from another laser.
//! - An approval is for one device. `SafeFrame::laser_points` gives its points
//!   only to the device a human approved this very zone for.
//! - Inside the zone there may be dead areas. The mirrors lag behind what they
//!   are told, so a point is lit only if the whole way they may still be on
//!   keeps clear of every dead area.
//! - Fail closed. A zone file that is damaged or was edited by hand makes
//!   everything dark until a human sets the zone again.
//! - A zone nobody has approved yet is good for the simulator only:
//!   `SafeFrame::laser_points` gives nothing.
//!
//! This is software. Where the laser itself can enforce a zone (LaserCube
//! Ultra MK2 / Pro in Ether Dream mode), that device zone is set as well.
//!
//! Checks, in order:
//! 1. Zone: a point stays lit only if it and the point before it are inside
//!    the (convex) zone, so no lit line can cross its edge. Points outside
//!    are pulled onto the edge, dark, so the mirrors never aim outside.
//! 2. Dead areas: see `LAG` and `may_touch`.
//! 3. Blackout, or no valid zone: everything dark.
//! 4. Brightness cap.
//! 5. Static beam: if the lit points cover too small an area, or too much of
//!    the frame's light piles up in one spot, the whole frame goes dark.

use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::laser::Point;

/// Which laser a zone belongs to. No two lasers ever get the same one, and a
/// removed laser's is not given out again, so its zone cannot end up with
/// another laser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaserId(String);

impl LaserId {
    /// The laser the app starts with.
    pub fn first() -> Self {
        Self("1".into())
    }

    /// For a laser that is new: the time and a random number.
    pub fn fresh() -> Self {
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        Self(format!("{time:x}{:016x}", RandomState::new().build_hasher().finish()))
    }

    /// Reads a stored one. It becomes part of a file name, so nothing but the
    /// characters `fresh` uses is let through.
    pub fn parse(text: &str) -> Option<Self> {
        let sound = (1..=32).contains(&text.len()) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        sound.then(|| Self(text.into()))
    }

    pub fn text(&self) -> &str {
        &self.0
    }
}

/// A real laser, by its hardware (MAC) address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceId(pub [u8; 6]);

impl DeviceId {
    /// Reads twelve hexadecimal digits. Nothing but zeros is no device.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 12 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut id = [0u8; 6];
        for (i, byte) in id.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
        }
        Self(id).real()
    }

    fn real(self) -> Option<Self> {
        (self.0 != [0; 6]).then_some(self)
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02X}"))
    }
}

/// The area light may reach: a rectangle in scanner coordinates (-1..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// Why a rectangle is not a usable zone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoneError {
    NotANumber,
    OutOfRange,
    TooSmall,
}

impl fmt::Display for ZoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotANumber => "enthält ungültige Zahlen",
            Self::OutOfRange => "reicht über den Bereich des Lasers (-1 bis 1) hinaus",
            Self::TooSmall => "ist zu klein",
        })
    }
}

impl Zone {
    /// The zone a fresh installation starts with.
    pub const STANDARD: Zone = Zone { x0: -0.9, y0: -0.9, x1: 0.9, y1: 0.9 };
    /// The zone a human begins with for a device nobody has approved one for.
    pub const START: Zone = Zone { x0: -0.25, y0: -0.25, x1: 0.25, y1: 0.25 };
    /// Smallest width and height of a dead area.
    pub const MIN_DEAD_SIDE: f32 = 0.02;
    /// Smallest width and height. Anything smaller could only show what the
    /// static-beam check blocks anyway.
    pub const MIN_SIDE: f32 = 0.1;

    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Result<Self, ZoneError> {
        let zone = Self { x0, y0, x1, y1 };
        zone.check()?;
        Ok(zone)
    }

    pub fn check(&self) -> Result<(), ZoneError> {
        self.check_sides(Self::MIN_SIDE)
    }

    /// The same for a dead area, which may be smaller.
    pub fn check_dead(&self) -> Result<(), ZoneError> {
        self.check_sides(Self::MIN_DEAD_SIDE)
    }

    fn check_sides(&self, smallest: f32) -> Result<(), ZoneError> {
        let all = [self.x0, self.y0, self.x1, self.y1];
        if all.iter().any(|v| !v.is_finite()) {
            return Err(ZoneError::NotANumber);
        }
        if all.iter().any(|v| v.abs() > 1.0) {
            return Err(ZoneError::OutOfRange);
        }
        if self.x1 - self.x0 < smallest || self.y1 - self.y0 < smallest {
            return Err(ZoneError::TooSmall);
        }
        Ok(())
    }

    /// False for anything outside, and for coordinates that are no numbers.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }

    /// The point of the zone closest to (x, y); its middle for no-numbers.
    fn nearest(&self, x: f32, y: f32) -> (f32, f32) {
        if !x.is_finite() || !y.is_finite() {
            return ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0);
        }
        (x.clamp(self.x0, self.x1), y.clamp(self.y0, self.y1))
    }
}

/// Where the zone in use comes from.
#[derive(Clone, Debug, PartialEq)]
enum Origin {
    /// The built-in standard: nobody has looked at it. Simulator only.
    Standard,
    /// A human set it through `change_zone`, now or in an earlier run, for
    /// this device. None: before there was a device, so for the simulator.
    Approved(Option<DeviceId>),
    /// The stored zone cannot be trusted. Everything stays dark.
    Broken(String),
}

/// What the user can set while a show runs.
#[derive(Clone, Debug)]
pub struct SafetyConfig {
    pub blackout: bool,
    /// Upper limit for every colour channel, 0..1.
    pub max_brightness: f32,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self { blackout: false, max_brightness: 0.8 }
    }
}

/// Smallest width or height (in normalized units) the lit part of a frame
/// must span. Anything smaller counts as a static beam.
const MIN_EXTENT: f32 = 0.1;
/// Largest share of a frame's lit points allowed in one small grid cell.
const MAX_HOTSPOT_SHARE: f32 = 0.35;
const HOTSPOT_CELL: f32 = 0.04;

/// How many points the mirrors may lag behind. Where they are when a point is
/// lit depends on the last points before it; with this many, what is left of
/// everything older is smaller than `DEAD_MARGIN`, even after a jump across
/// the whole picture, for mirrors that need up to 7 points to follow (a time
/// constant of 0.23 ms at 30,000 points per second).
const LAG: usize = 32;
/// Every dead area counts as this much larger on each side.
const DEAD_MARGIN: f32 = 0.03;
pub const MAX_DEAD_AREAS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum SafetyStatus {
    Ok,
    Blackout,
    StaticBeamBlocked,
    /// The stored zone is damaged: dark until a human sets it again.
    ZoneBroken,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SafetyReport {
    pub status: SafetyStatus,
    pub lit_points: usize,
    /// Lit points the zone check switched off.
    pub zone_blanked: usize,
}

/// A frame that has passed the safety stage. Nothing else can make one, and
/// outputs accept nothing else.
#[derive(Clone, Debug, PartialEq)]
pub struct SafeFrame {
    points: Vec<Point>,
    report: SafetyReport,
    /// The device a human approved this zone for.
    cleared_for: Option<DeviceId>,
    dark_after_gap: usize,
}

impl Default for SafeFrame {
    fn default() -> Self {
        Self { points: Vec::new(), report: SafetyReport { status: SafetyStatus::Ok, lit_points: 0, zone_blanked: 0 }, cleared_for: None, dark_after_gap: 0 }
    }
}

impl SafeFrame {
    /// For the simulator and for rendered previews.
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    pub fn report(&self) -> &SafetyReport {
        &self.report
    }

    /// For a real laser: nothing unless a human has approved the zone, and for
    /// this very device.
    pub fn laser_points(&self, device: &DeviceId) -> Option<&[Point]> {
        (self.cleared_for == Some(*device)).then_some(&self.points[..])
    }

    /// How many points an output has to keep dark after a gap in its stream,
    /// or when it goes on in the middle of a frame: until the mirrors have
    /// certainly left the place where they were.
    pub fn dark_after_gap(&self) -> usize {
        self.dark_after_gap
    }

    /// Switches every point off. Used when blackout hits a held picture.
    pub fn black_out(&mut self) {
        blank_all(&mut self.points);
        self.report = SafetyReport { status: SafetyStatus::Blackout, lit_points: 0, zone_blanked: 0 };
    }
}

/// What a real laser output implements. It only ever sees safe frames.
pub trait LaserOutput {
    fn send(&mut self, frame: &SafeFrame) -> anyhow::Result<()>;
}

/// The phrase a human types to change the zone.
pub const ZONE_PHRASE: &str = "ZONE ÄNDERN";

/// A human's wish for a new zone, as the dialog collects it.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneRequest {
    /// The laser the human was asked about.
    pub laser: LaserId,
    /// The device this laser stood for when the human was asked.
    pub device: Option<DeviceId>,
    pub zone: Zone,
    /// Areas inside the zone that stay dark.
    pub dead: Vec<Zone>,
    /// What was typed into the confirmation field.
    pub typed: String,
    /// "I have checked the new area: nobody is in it."
    pub area_checked: bool,
}

/// What still stands between a request and the new zone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoneBlocker {
    /// The request is about another laser.
    WrongLaser,
    /// The laser has been given another device since.
    WrongDevice,
    /// The laser must be dark while its zone changes.
    BlackoutOff,
    PhraseMissing,
    AreaNotChecked,
    BadZone(ZoneError),
    /// Which of the dead areas, counted from 0, and why.
    BadDeadArea(usize, ZoneError),
    TooManyDeadAreas,
    /// The new zone could not be stored, so it would be lost on restart.
    NotStored,
}

pub struct SafetyStage {
    pub config: SafetyConfig,
    laser: LaserId,
    device: Option<DeviceId>,
    zone: Zone,
    dead: Vec<Zone>,
    origin: Origin,
    /// Where the zone is stored. None: in memory only (previews, tests).
    store: Option<PathBuf>,
    /// Where the last frame ended, as it came in.
    last: Option<(f32, f32)>,
}

impl SafetyStage {
    /// A stage with the standard zone, not approved, that stores nothing: for
    /// previews, and where there is no folder to store a zone in.
    pub fn new(config: SafetyConfig) -> Self {
        Self { config, laser: LaserId::fresh(), device: None, zone: Zone::STANDARD, dead: Vec::new(), origin: Origin::Standard, store: None, last: None }
    }

    /// A stage with the zone stored for `laser` in `folder`. No file: the
    /// standard zone, not approved. A file that is damaged, edited by hand or
    /// from another laser: all dark. A zone approved for another device than
    /// `device`: not approved.
    pub fn load(config: SafetyConfig, laser: LaserId, device: Option<DeviceId>, folder: &Path) -> Self {
        let store = folder.join(format!("zone-{}.txt", laser.text()));
        let nothing = |origin| (Zone::STANDARD, Vec::new(), origin);
        let (zone, dead, origin) = match std::fs::read_to_string(&store) {
            Ok(text) => match parse_zone(&text, &laser) {
                Ok(stored) => (stored.zone, stored.dead, Origin::Approved(stored.device)),
                Err(why) => nothing(Origin::Broken(why)),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => nothing(Origin::Standard),
            Err(e) => nothing(Origin::Broken(format!("Zonendatei nicht lesbar: {e}"))),
        };
        Self { config, laser, device: device.and_then(DeviceId::real), zone, dead, origin, store: Some(store), last: None }
    }

    /// Tests only: any zone, as if approved.
    #[cfg(test)]
    pub(crate) fn with_zone(config: SafetyConfig, zone: Zone) -> Self {
        Self::with_dead(config, zone, &[], None)
    }

    /// Tests only: any zone with dead areas, as if approved for `device`.
    #[cfg(test)]
    pub(crate) fn with_dead(config: SafetyConfig, zone: Zone, dead: &[Zone], device: Option<DeviceId>) -> Self {
        zone.check().expect("a valid zone");
        Self { device, zone, dead: dead.to_vec(), origin: Origin::Approved(device), ..Self::new(config) }
    }

    /// The laser this stage and its zone belong to.
    pub fn laser(&self) -> &LaserId {
        &self.laser
    }

    /// The real laser it sends to, if there is one.
    pub fn device(&self) -> Option<DeviceId> {
        self.device
    }

    /// Gives the laser another device. The zone counts as approved only while
    /// it is the device a human approved it for.
    pub fn set_device(&mut self, device: Option<DeviceId>) {
        self.device = device.and_then(DeviceId::real);
    }

    pub fn zone(&self) -> Zone {
        self.zone
    }

    /// The areas inside the zone that stay dark.
    pub fn dead(&self) -> &[Zone] {
        &self.dead
    }

    /// True once a human has set the zone, in this run or an earlier one, for
    /// the device the laser has now.
    pub fn zone_approved(&self) -> bool {
        self.origin == Origin::Approved(self.device)
    }

    /// What a human begins with when changing the zone: the one there is, or a
    /// small one in the middle if this device has none yet.
    pub fn first_draft(&self) -> (Zone, Vec<Zone>) {
        let new_device = self.device.is_some() && !self.zone_approved();
        (if new_device { Zone::START } else { self.zone }, self.dead.clone())
    }

    /// `SafeFrame::dark_after_gap` of the frames this stage makes.
    pub fn dark_after_gap(&self) -> usize {
        if self.dead.is_empty() { 0 } else { LAG }
    }

    /// Why everything is dark, if the stored zone could not be trusted.
    pub fn zone_problem(&self) -> Option<&str> {
        match &self.origin {
            Origin::Broken(why) => Some(why),
            _ => None,
        }
    }

    /// Everything that still stands in the way of `request`.
    pub fn zone_blockers(&self, request: &ZoneRequest) -> Vec<ZoneBlocker> {
        let mut blockers = Vec::new();
        if request.laser != self.laser {
            blockers.push(ZoneBlocker::WrongLaser);
        }
        if request.device != self.device {
            blockers.push(ZoneBlocker::WrongDevice);
        }
        if !self.config.blackout {
            blockers.push(ZoneBlocker::BlackoutOff);
        }
        if let Err(e) = request.zone.check() {
            blockers.push(ZoneBlocker::BadZone(e));
        }
        if request.dead.len() > MAX_DEAD_AREAS {
            blockers.push(ZoneBlocker::TooManyDeadAreas);
        }
        for (i, area) in request.dead.iter().enumerate() {
            if let Err(e) = area.check_dead() {
                blockers.push(ZoneBlocker::BadDeadArea(i, e));
            }
        }
        if request.typed.trim() != ZONE_PHRASE {
            blockers.push(ZoneBlocker::PhraseMissing);
        }
        if !request.area_checked {
            blockers.push(ZoneBlocker::AreaNotChecked);
        }
        blockers
    }

    /// The one way to change the zone. Call it from the zone dialog only,
    /// with what a human entered there (a test keeps watch over that).
    /// Blackout stays on afterwards; the human lifts it.
    pub fn change_zone(&mut self, request: &ZoneRequest) -> Result<(), Vec<ZoneBlocker>> {
        let blockers = self.zone_blockers(request);
        if !blockers.is_empty() {
            return Err(blockers);
        }
        let new = Stored { device: self.device, zone: request.zone, dead: request.dead.clone() };
        if let Some(path) = &self.store
            && store_zone(path, &self.laser, &new).is_err()
        {
            return Err(vec![ZoneBlocker::NotStored]);
        }
        (self.zone, self.dead) = (new.zone, new.dead);
        self.origin = Origin::Approved(self.device);
        Ok(())
    }

    /// Turns a point stream into a safe frame.
    pub fn apply(&mut self, mut points: Vec<Point>) -> SafeFrame {
        let zone = self.zone;
        let mut zone_blanked = 0;
        let mut prev = self.last;
        for p in points.iter_mut() {
            for channel in [&mut p.color.r, &mut p.color.g, &mut p.color.b] {
                if !channel.is_finite() || *channel < 0.0 {
                    *channel = 0.0;
                }
            }
            let inside = zone.contains(p.x, p.y);
            let prev_inside = prev.is_none_or(|(x, y)| zone.contains(x, y));
            if p.is_lit() && !(inside && prev_inside) {
                p.color = Default::default();
                zone_blanked += 1;
            }
            prev = Some((p.x, p.y));
            if !inside {
                (p.x, p.y) = zone.nearest(p.x, p.y);
            }
        }
        self.last = prev;

        // Frames may be repeated or left out, so at the start of each one
        // nobody knows where the mirrors come from.
        if !self.dead.is_empty() {
            let path: Vec<(f32, f32)> = points.iter().map(|p| (p.x, p.y)).collect();
            for (i, p) in points.iter_mut().enumerate().filter(|(_, p)| p.is_lit()) {
                if i < LAG || self.dead.iter().any(|area| may_touch(&path[i + 1 - LAG..=i], area)) {
                    p.color = Default::default();
                    zone_blanked += 1;
                }
            }
        }

        let cleared_for = if self.zone_approved() { self.device } else { None };
        let dark_after_gap = self.dark_after_gap();
        let dark = |mut points: Vec<Point>, status| {
            blank_all(&mut points);
            SafeFrame { points, report: SafetyReport { status, lit_points: 0, zone_blanked }, cleared_for, dark_after_gap }
        };
        if matches!(self.origin, Origin::Broken(_)) {
            return dark(points, SafetyStatus::ZoneBroken);
        }
        if self.config.blackout {
            return dark(points, SafetyStatus::Blackout);
        }

        let cap = if self.config.max_brightness.is_finite() { self.config.max_brightness.clamp(0.0, 1.0) } else { 0.0 };
        for p in points.iter_mut() {
            p.color.r = p.color.r.min(cap);
            p.color.g = p.color.g.min(cap);
            p.color.b = p.color.b.min(cap);
        }

        let lit: Vec<&Point> = points.iter().filter(|p| p.is_lit()).collect();
        let lit_points = lit.len();
        if lit_points > 0 && is_static(&lit) {
            return dark(points, SafetyStatus::StaticBeamBlocked);
        }
        SafeFrame { points, report: SafetyReport { status: SafetyStatus::Ok, lit_points, zone_blanked }, cleared_for, dark_after_gap }
    }
}

/// Sixteen directions over half a turn, those that tell most first.
static DIRECTIONS: LazyLock<[(f32, f32); 16]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let angle = ((i as u8).reverse_bits() >> 4) as f32 * std::f32::consts::PI / 16.0;
        (angle.cos(), angle.sin())
    })
});

/// Whether mirrors on their way along `path` may be in the dead area, margin
/// included. Mirrors that lag behind cut corners, but they stay within the
/// convex hull of the points they were sent to. If a straight line fits
/// between that hull and the area, they cannot be in it. Only sixteen
/// directions are tried for that line; if none fits, the answer is yes.
fn may_touch(path: &[(f32, f32)], area: &Zone) -> bool {
    let (cx, cy) = ((area.x0 + area.x1) / 2.0, (area.y0 + area.y1) / 2.0);
    let (w, h) = ((area.x1 - area.x0) / 2.0 + DEAD_MARGIN, (area.y1 - area.y0) / 2.0 + DEAD_MARGIN);
    !DIRECTIONS.iter().any(|&(dx, dy)| {
        let (middle, half) = (cx * dx + cy * dy, w * dx.abs() + h * dy.abs());
        let (low, high) = path.iter().map(|&(x, y)| x * dx + y * dy).fold((f32::MAX, f32::MIN), |(low, high), v| (low.min(v), high.max(v)));
        low > middle + half || high < middle - half
    })
}

/// The folder where this computer keeps its zones, one file for each laser:
/// outside the repository, so neither an update nor a code change touches it.
pub fn zone_store_path() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support")
    } else if cfg!(windows) {
        var("APPDATA")?
    } else {
        var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))?
    };
    Some(dir.join("endlaser"))
}

const ZONE_FILE_HEADER: &str = "endlaser-zone 3";

/// What a zone file holds: everything a human approved in one go.
#[derive(Clone, Debug, PartialEq)]
struct Stored {
    device: Option<DeviceId>,
    zone: Zone,
    dead: Vec<Zone>,
}

fn zone_lines(laser: &LaserId, stored: &Stored) -> String {
    let device = stored.device.map_or("none".into(), |d| d.to_string());
    let four = |z: &Zone| format!("{} {} {} {}", z.x0, z.y0, z.x1, z.y1);
    let mut lines = format!("laser={}\ndevice={device}\nzone={}\n", laser.text(), four(&stored.zone));
    for area in &stored.dead {
        lines += &format!("dead={}\n", four(area));
    }
    lines
}

/// A check value over the stored numbers. It is no secret; it only tells a
/// file the app wrote from one that was damaged or edited by hand.
fn check_value(lines: &str) -> u64 {
    lines.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

fn zone_file(laser: &LaserId, stored: &Stored) -> String {
    let lines = zone_lines(laser, stored);
    format!("{ZONE_FILE_HEADER}\n{lines}check={:016x}\n", check_value(&lines))
}

fn parse_zone(text: &str, laser: &LaserId) -> Result<Stored, String> {
    let broken = |what: &str| format!("Zonendatei beschädigt ({what})");
    let four = |text: &str| -> Result<Zone, String> {
        let numbers: Vec<f32> = text.split(' ').map(str::parse).collect::<Result<_, _>>().map_err(|_| broken("keine Zahl"))?;
        let [x0, y0, x1, y1] = numbers[..] else { return Err(broken("unvollständig")) };
        Ok(Zone { x0, y0, x1, y1 })
    };
    let text = text.replace("\r\n", "\n");
    let mut lines = text.lines();
    if lines.next() != Some(ZONE_FILE_HEADER) {
        return Err(broken("unbekanntes Format"));
    }
    let mut value = |name: &str| lines.next().and_then(|l| l.strip_prefix(name)).ok_or_else(|| broken("unvollständig"));
    if value("laser=")? != laser.text() {
        return Err("Die Zonendatei gehört zu einem anderen Laser".into());
    }
    let device = match value("device=")? {
        "none" => None,
        id => Some(DeviceId::parse(id).ok_or_else(|| broken("unbekanntes Gerät"))?),
    };
    let zone = four(value("zone=")?)?;
    let dead = lines.map_while(|l| l.strip_prefix("dead=")).map(four).collect::<Result<Vec<_>, _>>()?;
    let stored = Stored { device, zone, dead };
    // Written again it has to be the same file, check value and all. So
    // nothing can be missing, added or changed.
    if zone_file(laser, &stored) != text {
        return Err(broken("von Hand geändert oder abgeschnitten"));
    }
    stored.zone.check().map_err(|e| broken(&format!("Zone {e}")))?;
    if stored.dead.len() > MAX_DEAD_AREAS {
        return Err(broken("zu viele tote Bereiche"));
    }
    stored.dead.iter().try_for_each(Zone::check_dead).map_err(|e| broken(&format!("toter Bereich {e}")))?;
    Ok(stored)
}

fn store_zone(path: &Path, laser: &LaserId, stored: &Stored) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written next to the file and moved over it, so a crash leaves either
    // the old zone or the new one, never half of one.
    let draft = path.with_extension("neu");
    std::fs::write(&draft, zone_file(laser, stored))?;
    std::fs::rename(&draft, path)
}

fn is_static(lit: &[&Point]) -> bool {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut cells: HashMap<(i32, i32), usize> = HashMap::new();
    for p in lit {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
        let cell = ((p.x / HOTSPOT_CELL).floor() as i32, (p.y / HOTSPOT_CELL).floor() as i32);
        *cells.entry(cell).or_default() += 1;
    }
    let too_small = (x1 - x0).max(y1 - y0) < MIN_EXTENT;
    let hottest = cells.values().copied().max().unwrap_or(0);
    let hotspot = hottest as f32 / lit.len() as f32 > MAX_HOTSPOT_SHARE;
    too_small || hotspot
}

fn blank_all(pts: &mut [Point]) {
    for p in pts {
        p.color = Default::default();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::laser::Rgb;

    const GREEN: Rgb = Rgb { r: 0.0, g: 1.0, b: 0.0 };

    fn circle(n: usize, r: f32) -> Vec<Point> {
        (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                Point::lit(r * a.cos(), r * a.sin(), GREEN)
            })
            .collect()
    }

    /// The rule itself, as a check on any stream of frames: every point lies
    /// inside the zone, and a lit point also has its predecessor inside, so
    /// no lit line touches the outside. `last` carries over between frames.
    pub(crate) fn assert_inside(zone: &Zone, frame: &SafeFrame, last: &mut Option<(f32, f32)>, what: &str) {
        for p in frame.points() {
            assert!(zone.contains(p.x, p.y), "{what}: a point at ({}, {}) is outside the zone {zone:?}", p.x, p.y);
            for c in [p.color.r, p.color.g, p.color.b] {
                assert!((0.0..=1.0).contains(&c), "{what}: colour value {c}");
            }
            if p.is_lit()
                && let Some((x, y)) = *last
            {
                assert!(zone.contains(x, y), "{what}: a lit line comes in from outside the zone");
            }
            *last = Some((p.x, p.y));
        }
    }

    pub(crate) fn request(laser: &LaserId, zone: Zone) -> ZoneRequest {
        ZoneRequest { laser: laser.clone(), device: None, zone, dead: Vec::new(), typed: ZONE_PHRASE.into(), area_checked: true }
    }

    /// An empty folder for zones, which the test removes at its end.
    pub(crate) fn temp_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("endlaser-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn dark_config() -> SafetyConfig {
        SafetyConfig { blackout: true, ..Default::default() }
    }

    const WALL: Zone = Zone { x0: -0.3, y0: 0.1, x1: 0.4, y1: 0.6 };
    pub(crate) const DEVICE: DeviceId = DeviceId([0x0A, 0x1B, 0x2C, 0x3D, 0x4E, 0x5F]);

    #[test]
    fn a_normal_shape_passes() {
        let mut s = SafetyStage::new(SafetyConfig::default());
        let frame = s.apply(circle(300, 0.5));
        assert_eq!(frame.report().status, SafetyStatus::Ok);
        assert_eq!(frame.report().lit_points, 300);
    }

    #[test]
    fn a_single_spot_is_blocked() {
        let mut s = SafetyStage::new(SafetyConfig::default());
        let frame = s.apply(vec![Point::lit(0.1, 0.1, GREEN); 300]);
        assert_eq!(frame.report().status, SafetyStatus::StaticBeamBlocked);
        assert!(frame.points().iter().all(|p| !p.is_lit()));
    }

    #[test]
    fn a_hotspot_next_to_a_line_is_blocked() {
        // A finger resting on the canvas while a stroke exists elsewhere.
        let mut s = SafetyStage::new(SafetyConfig::default());
        let mut pts = vec![Point::lit(0.0, 0.0, GREEN); 200];
        pts.extend((0..100).map(|i| Point::lit(-0.5 + i as f32 / 100.0, 0.5, GREEN)));
        assert_eq!(s.apply(pts).report().status, SafetyStatus::StaticBeamBlocked);
    }

    #[test]
    fn nothing_leaves_the_zone() {
        let mut s = SafetyStage::new(SafetyConfig::default());
        let frame = s.apply(circle(400, 1.2)); // reaches beyond the 0.9 zone
        assert!(frame.report().zone_blanked > 0);
        assert!(frame.points().iter().any(|p| p.is_lit()), "the part inside still shows");
        assert_inside(&Zone::STANDARD, &frame, &mut None, "circle");
    }

    #[test]
    fn a_line_from_outside_is_dark_also_across_frames() {
        let mut s = SafetyStage::with_zone(SafetyConfig::default(), WALL);
        let mut last = None;
        // The first frame ends outside; the next begins inside, lit.
        let first = s.apply(vec![Point::lit(0.0, 0.3, GREEN), Point::lit(0.9, 0.3, GREEN)]);
        assert_inside(&WALL, &first, &mut last, "first");
        let second = s.apply((0..50).map(|i| Point::lit(-0.2 + i as f32 * 0.01, 0.2 + i as f32 * 0.005, GREEN)).collect());
        assert!(!second.points()[0].is_lit(), "the line from outside into the zone stays dark");
        assert!(second.points()[1].is_lit());
        assert_inside(&WALL, &second, &mut last, "second");
    }

    #[test]
    fn numbers_that_are_none_end_dark_in_the_zone() {
        let mut s = SafetyStage::with_zone(SafetyConfig::default(), WALL);
        let wild = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30, 0.2];
        let mut pts = Vec::new();
        for &x in &wild {
            for &y in &wild {
                for &c in &wild {
                    pts.push(Point::lit(x, y, Rgb { r: c, g: 1.0, b: -c }));
                }
            }
        }
        let frame = s.apply(pts);
        assert_inside(&WALL, &frame, &mut None, "wild numbers");
        assert!(frame.points().iter().all(|p| p.x.is_finite() && p.y.is_finite()));
    }

    #[test]
    fn brightness_is_capped() {
        let mut s = SafetyStage::new(SafetyConfig { max_brightness: 0.3, ..Default::default() });
        let frame = s.apply(circle(100, 0.5));
        assert!(frame.points().iter().all(|p| p.color.g <= 0.3));
        let mut s = SafetyStage::new(SafetyConfig { max_brightness: f32::NAN, ..Default::default() });
        assert!(s.apply(circle(100, 0.5)).points().iter().all(|p| !p.is_lit()), "no number as cap means dark");
    }

    #[test]
    fn blackout_wins() {
        let mut s = SafetyStage::new(SafetyConfig { blackout: true, ..Default::default() });
        let frame = s.apply(circle(100, 0.5));
        assert_eq!(frame.report().status, SafetyStatus::Blackout);
        assert!(frame.points().iter().all(|p| !p.is_lit()));
    }

    #[test]
    fn zones_must_be_sound() {
        assert!(Zone::new(-0.5, -0.5, 0.5, 0.5).is_ok());
        assert_eq!(Zone::new(-0.5, -0.5, f32::NAN, 0.5), Err(ZoneError::NotANumber));
        assert_eq!(Zone::new(-1.5, -0.5, 0.5, 0.5), Err(ZoneError::OutOfRange));
        assert_eq!(Zone::new(0.5, -0.5, -0.5, 0.5), Err(ZoneError::TooSmall), "inside out");
        assert_eq!(Zone::new(0.0, 0.0, 0.05, 0.5), Err(ZoneError::TooSmall));
    }

    #[test]
    fn the_zone_changes_only_with_all_three_approvals() {
        let mut s = SafetyStage::new(SafetyConfig::default());
        let good = request(s.laser(), WALL);

        assert_eq!(s.change_zone(&good), Err(vec![ZoneBlocker::BlackoutOff]), "not while the laser is on");
        s.config.blackout = true;
        let untyped = ZoneRequest { typed: "zone ändern".into(), ..good.clone() };
        assert_eq!(s.change_zone(&untyped), Err(vec![ZoneBlocker::PhraseMissing]), "the phrase, exactly");
        let unchecked = ZoneRequest { area_checked: false, ..good.clone() };
        assert_eq!(s.change_zone(&unchecked), Err(vec![ZoneBlocker::AreaNotChecked]));
        let bad = request(s.laser(), Zone { x0: -2.0, ..WALL });
        assert_eq!(s.change_zone(&bad), Err(vec![ZoneBlocker::BadZone(ZoneError::OutOfRange)]));
        assert_eq!(s.zone(), Zone::STANDARD, "nothing changed so far");
        assert!(!s.zone_approved());

        assert_eq!(s.change_zone(&good), Ok(()));
        assert_eq!(s.zone(), WALL);
        assert!(s.zone_approved());
        assert!(s.config.blackout, "blackout stays on; the human lifts it");
    }

    #[test]
    fn a_standard_zone_never_reaches_a_laser() {
        let mut s = SafetyStage::new(SafetyConfig::default());
        let frame = s.apply(circle(300, 0.5));
        assert!(frame.points().iter().any(|p| p.is_lit()), "the simulator shows it");
        assert!(frame.laser_points(&DEVICE).is_none(), "a laser gets nothing");
        assert!(SafeFrame::default().laser_points(&DEVICE).is_none());

        s.set_device(Some(DEVICE));
        assert!(s.apply(circle(300, 0.5)).laser_points(&DEVICE).is_none(), "not approved");
        s.config.blackout = true;
        s.change_zone(&ZoneRequest { device: Some(DEVICE), ..request(&s.laser().clone(), Zone::STANDARD) }).unwrap();
        s.config.blackout = false;
        assert!(s.apply(circle(300, 0.5)).laser_points(&DEVICE).is_some());
    }

    #[test]
    fn an_approval_is_for_one_device_only() {
        let (folder, id, other) = (temp_folder("device"), LaserId::first(), DeviceId([2, 0, 0, 0, 0, 1]));
        let load = |device| SafetyStage::load(SafetyConfig::default(), id.clone(), device, &folder);
        let cleared = |stage: &mut SafetyStage| [DEVICE, other, DeviceId([0; 6])].map(|d| stage.apply(circle(300, 0.2)).laser_points(&d).is_some());

        // Approved before there was a device: good for no device at all.
        let mut s = load(None);
        s.config.blackout = true;
        s.change_zone(&request(&id, WALL)).unwrap();
        assert!(s.zone_approved());
        assert_eq!(cleared(&mut s), [false; 3]);
        s.set_device(Some(DEVICE));
        assert!(!s.zone_approved());
        assert_eq!((cleared(&mut s), s.first_draft().0), ([false; 3], Zone::START));

        // The request has to be about the device the laser has.
        assert_eq!(s.change_zone(&request(&id, WALL)), Err(vec![ZoneBlocker::WrongDevice]));
        s.change_zone(&ZoneRequest { device: Some(DEVICE), ..request(&id, WALL) }).unwrap();
        assert_eq!((cleared(&mut s), s.first_draft().0), ([true, false, false], WALL));

        // The same after a restart, and nothing for any other device.
        assert_eq!(cleared(&mut load(Some(DEVICE))), [true, false, false]);
        for device in [None, Some(other), Some(DeviceId([0; 6]))] {
            let mut s = load(device);
            assert!(!s.zone_approved(), "{device:?}");
            assert_eq!(cleared(&mut s), [false; 3], "{device:?}");
        }
        s.set_device(Some(other));
        assert_eq!(cleared(&mut s), [false; 3]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn device_ids_read_back_and_nonsense_is_none() {
        assert_eq!(DEVICE.to_string(), "0A1B2C3D4E5F");
        assert_eq!(DeviceId::parse("0A1B2C3D4E5F"), Some(DEVICE));
        assert_eq!(DeviceId::parse("0a1b2c3d4e5f"), Some(DEVICE));
        for bad in ["", "000000000000", "0A1B2C3D4E5", "0A1B2C3D4E5FF", "0A:1B:2C:3D:", "+A1B2C3D4E5F", "ää1B2C3D4"] {
            assert_eq!(DeviceId::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn dead_areas_are_stored_with_the_zone_and_have_to_be_sound() {
        let (folder, id) = (temp_folder("dead"), LaserId::first());
        let mut s = SafetyStage::load(dark_config(), id.clone(), None, &folder);
        let area = Zone { x0: 0.0, y0: 0.2, x1: 0.1, y1: 0.22001 };
        let asked = |dead: Vec<Zone>| ZoneRequest { dead, ..request(&id, WALL) };
        for (bad, why) in [
            (Zone { x0: f32::NAN, ..area }, ZoneError::NotANumber),
            (Zone { y1: f32::INFINITY, ..area }, ZoneError::NotANumber),
            (Zone { x1: 1.1, ..area }, ZoneError::OutOfRange),
            (Zone { x0: 0.1, x1: 0.0, ..area }, ZoneError::TooSmall),
        ] {
            assert_eq!(s.change_zone(&asked(vec![area, bad])), Err(vec![ZoneBlocker::BadDeadArea(1, why)]));
        }
        assert_eq!(s.change_zone(&asked(vec![area; 9])), Err(vec![ZoneBlocker::TooManyDeadAreas]));
        assert!(s.dead().is_empty() && !s.zone_approved());

        for dead in [vec![area; 8], vec![area]] {
            s.change_zone(&asked(dead.clone())).unwrap();
            let again = SafetyStage::load(SafetyConfig::default(), id.clone(), None, &folder);
            assert_eq!((again.zone(), again.dead(), again.zone_approved()), (WALL, &dead[..], true));
        }

        // Taken out, made smaller, one too many or no number, by hand or with
        // a check value that fits: dark.
        let stored = |dead: Vec<Zone>| Stored { device: Some(DEVICE), zone: WALL, dead };
        let good = zone_file(&id, &stored(vec![area]));
        let line = good.lines().find(|l| l.starts_with("dead=")).unwrap();
        assert_eq!(parse_zone(&good, &id), Ok(stored(vec![area])));
        for bad in [
            good.replace(&format!("{line}\n"), ""),
            good.replace(line, &format!("{line}\n{line}")),
            good.replace("0.22001", "0.2200"),
            good.replace("0A1B", "0A1C"),
            good.clone() + "x\n",
            zone_file(&id, &stored(vec![area; 9])),
            zone_file(&id, &stored(vec![Zone { x0: f32::NAN, ..area }])),
            zone_file(&id, &stored(vec![Zone { x1: -0.5, ..area }])),
        ] {
            assert_ne!(bad, good);
            assert!(parse_zone(&bad, &id).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_line_stops_before_a_dead_area_and_goes_on_after_it() {
        let dead = Zone { x0: -0.1, y0: -0.1, x1: 0.1, y1: 0.1 };
        let mut s = SafetyStage::with_dead(SafetyConfig::default(), Zone::STANDARD, &[dead], Some(DEVICE));
        let line = |y: f32| (0..400).map(|i| Point::lit(-0.8 + i as f32 * 0.004, y, GREEN)).collect::<Vec<_>>();
        let lit = |f: &SafeFrame| f.points().iter().map(|p| p.is_lit()).collect::<Vec<_>>();
        let across = s.apply(line(0.0));
        assert_eq!((across.dark_after_gap(), s.dark_after_gap()), (LAG, LAG));
        for (p, lit) in across.points().iter().zip(lit(&across)).skip(LAG) {
            // Before it up to the margin; after it once all has settled.
            let clear = p.x < -0.1 - DEAD_MARGIN - 1e-4 || p.x > 0.1 + DEAD_MARGIN + LAG as f32 * 0.004;
            let near = p.x < -0.1 - DEAD_MARGIN + 1e-4 || p.x > 0.1 + DEAD_MARGIN + (LAG - 2) as f32 * 0.004;
            assert!(if lit { near } else { !clear }, "{} is lit: {lit}", p.x);
        }
        let beside = s.apply(line(0.2));
        assert!(lit(&beside)[..LAG].iter().all(|&l| !l) && lit(&beside)[LAG..].iter().all(|&l| l));
        assert_eq!(SafetyStage::new(SafetyConfig::default()).apply(line(0.0)).dark_after_gap(), 0);
    }

    /// Mirrors that follow the points with a delay, worked out here on their
    /// own terms, not the way the safety stage does it.
    pub(crate) struct Mirrors {
        /// How many points it takes to follow, and where the beam is. The
        /// second position is for mirrors with two delays, one after another.
        beams: Vec<(f32, [(f32, f32); 2])>,
        pub(crate) lit: usize,
    }

    impl Mirrors {
        pub(crate) fn new() -> Self {
            let two = |slow: f32| (slow, [(0.0, 0.0); 2]);
            Self { beams: [0.2, 3.0, 4.5, 6.0].map(two).to_vec(), lit: 0 }
        }

        /// Sends points; the first `dark` ones are switched off, as an output
        /// does after a gap. Wherever a beam is while it is lit, it must not
        /// be in a dead area.
        pub(crate) fn follow(&mut self, points: &[Point], dark: usize, dead: &[Zone], what: &str) {
            for (i, p) in points.iter().enumerate() {
                let lit = p.is_lit() && i >= dark;
                self.lit += usize::from(lit);
                for (slow, [one, two]) in &mut self.beams {
                    let toward = |from: (f32, f32), to: (f32, f32), slow: f32| {
                        let left = (-0.25 / slow).exp(); // a quarter of a point
                        (to.0 + (from.0 - to.0) * left, to.1 + (from.1 - to.1) * left)
                    };
                    for _ in 0..4 {
                        *one = toward(*one, (p.x, p.y), *slow);
                        *two = toward(*two, *one, *slow / 2.0);
                        // Two delays are as slow as one that is longer.
                        for beam in [Some(*one), (*slow < 5.0).then_some(*two)].into_iter().flatten() {
                            let hit = lit && dead.iter().any(|d| beam.0 > d.x0 && beam.0 < d.x1 && beam.1 > d.y0 && beam.1 < d.y1);
                            assert!(!hit, "{what}: light in a dead area at {beam:?}, mirrors {slow} points behind");
                        }
                    }
                }
            }
        }
    }

    /// What a network does to a stream of frames: some come twice, some never,
    /// and some break off and go on in the middle of another one.
    pub(crate) struct BadLine(pub(crate) u64);

    impl BadLine {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }

        pub(crate) fn send(&mut self, frame: &SafeFrame, to: &mut Mirrors, dead: &[Zone], what: &str) {
            let points = frame.points();
            match self.next() % 6 {
                0 => {}
                1 => (0..3).for_each(|_| to.follow(points, 0, dead, what)),
                2 if !points.is_empty() => {
                    to.follow(&points[..self.next() as usize % points.len()], 0, dead, what);
                    to.follow(&points[self.next() as usize % points.len()..], frame.dark_after_gap(), dead, what);
                }
                _ => to.follow(points, 0, dead, what),
            }
        }
    }

    /// The worst a stream of points can do: wait somewhere, then jump, fully
    /// lit, over, along and into the dead areas.
    #[test]
    fn slow_mirrors_never_light_a_dead_area() {
        let sets: [&[Zone]; 4] = [
            &[Zone { x0: -0.2, y0: -0.2, x1: 0.2, y1: 0.2 }],
            &[Zone { x0: -0.01, y0: -1.0, x1: 0.01, y1: 1.0 }],
            &[Zone { x0: 0.3, y0: 0.3, x1: 1.0, y1: 1.0 }, Zone { x0: -1.0, y0: -0.4, x1: -0.5, y1: -0.35 }],
            &[Zone { x0: -0.5, y0: -0.5, x1: 0.1, y1: 0.1 }, Zone { x0: -0.1, y0: -0.1, x1: 0.5, y1: 0.5 }],
        ];
        let full = Zone { x0: -1.0, y0: -1.0, x1: 1.0, y1: 1.0 };
        let mut dice = BadLine(7);
        for (n, dead) in sets.into_iter().enumerate() {
            let mut stage = SafetyStage::with_dead(SafetyConfig { max_brightness: 1.0, ..Default::default() }, full, dead, Some(DEVICE));
            let (mut mirrors, mut line) = (Mirrors::new(), BadLine(n as u64 + 1));
            for _ in 0..600 {
                let mut points = Vec::new();
                while points.len() < 400 {
                    // Often right beside a dead area, just outside the margin.
                    let d = dead[dice.next() as usize % dead.len()];
                    let near = |lo: f32, hi: f32, r: u64| [lo - DEAD_MARGIN - 1e-3, hi + DEAD_MARGIN + 1e-3, (lo + hi) / 2.0][r as usize % 3];
                    let any = |r: u64| (r % 2001) as f32 / 1000.0 - 1.0;
                    let (x, y) = if dice.next() % 3 == 0 { (near(d.x0, d.x1, dice.next()), near(d.y0, d.y1, dice.next())) } else { (any(dice.next()), any(dice.next())) };
                    let wait = [1, 5, 20, 33, 60][dice.next() as usize % 5];
                    points.extend((0..wait).map(|_| Point::lit(x, y, GREEN)));
                }
                line.send(&stage.apply(points), &mut mirrors, dead, "jumps");
            }
            assert!(mirrors.lit > 10_000, "set {n}: only {} points were lit", mirrors.lit);
        }
    }

    #[test]
    fn the_zone_survives_a_restart() {
        let (folder, id) = (temp_folder("restart"), LaserId::first());
        let mut s = SafetyStage::load(dark_config(), id.clone(), None, &folder);
        assert_eq!(s.zone(), Zone::STANDARD);
        assert!(!s.zone_approved(), "no file yet: standard zone, simulator only");
        s.change_zone(&request(&id, WALL)).unwrap();

        let again = SafetyStage::load(SafetyConfig::default(), id, None, &folder);
        assert_eq!(again.zone(), WALL);
        assert!(again.zone_approved());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn every_laser_keeps_a_zone_of_its_own() {
        let folder = temp_folder("two-lasers");
        let (a, b) = (LaserId::first(), LaserId::fresh());
        let other = Zone { x0: -0.8, y0: -0.7, x1: -0.2, y1: 0.0 };
        let load = |id: &LaserId| SafetyStage::load(dark_config(), id.clone(), None, &folder);

        load(&a).change_zone(&request(&a, WALL)).unwrap();
        assert!(load(&a).zone_approved());
        assert!(!load(&b).zone_approved(), "one laser's approval does not count for another");
        assert_eq!(load(&b).zone(), Zone::STANDARD);

        load(&b).change_zone(&request(&b, other)).unwrap();
        assert_eq!((load(&a).zone(), load(&b).zone()), (WALL, other));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_zone_for_another_laser_is_refused() {
        let folder = temp_folder("mixed-up");
        let (a, b) = (LaserId::first(), LaserId::fresh());
        let load = |id: &LaserId| SafetyStage::load(dark_config(), id.clone(), None, &folder);
        let file = |id: &LaserId| load(id).store.unwrap();

        // A complete request, but about the other laser.
        let mut stage = load(&b);
        assert_eq!(stage.change_zone(&request(&a, WALL)), Err(vec![ZoneBlocker::WrongLaser]));
        assert!(!stage.zone_approved() && !file(&b).exists());

        // The other laser's file, as it is and with the name written over.
        load(&a).change_zone(&request(&a, WALL)).unwrap();
        let text = std::fs::read_to_string(file(&a)).unwrap();
        let renamed = text.replace("laser=1\n", &format!("laser={}\n", b.text()));
        assert_ne!(renamed, text);
        for (text, why) in [(text, "gehört zu einem anderen Laser"), (renamed, "von Hand geändert")] {
            std::fs::write(file(&b), text).unwrap();
            let mut stage = SafetyStage::load(SafetyConfig::default(), b.clone(), None, &folder);
            assert!(stage.zone_problem().is_some_and(|p| p.contains(why)) && !stage.zone_approved());
            let frame = stage.apply(circle(300, 0.5));
            assert_eq!(frame.report().status, SafetyStatus::ZoneBroken);
            assert!(frame.points().iter().all(|p| !p.is_lit()) && frame.cleared_for.is_none());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_laser_id_is_unique_and_never_a_path() {
        let ids: std::collections::HashSet<String> = (0..1000).map(|_| LaserId::fresh().text().to_string()).collect();
        assert_eq!(ids.len(), 1000);
        assert!(ids.iter().all(|id| LaserId::parse(id).is_some_and(|p| p.text() == id && p != LaserId::first())));
        for bad in ["", "../1", "/1", "1/..", "1.txt", "A", " 1", "ä", "\0", &"1".repeat(33)] {
            assert_eq!(LaserId::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_damaged_or_hand_edited_zone_file_means_dark() {
        let id = LaserId::first();
        let wall = Stored { device: None, zone: WALL, dead: Vec::new() };
        let good = zone_file(&id, &wall);
        assert_eq!(parse_zone(&good, &id), Ok(wall.clone()));
        assert_eq!(parse_zone(&good.replace('\n', "\r\n"), &id), Ok(wall), "line endings do not matter");
        let widened = good.replace("zone=-0.3 0.1 0.4", "zone=-0.3 0.1 1");
        assert_ne!(widened, good);
        let cut = &good[..good.len() / 2];
        for (text, what) in [(widened.as_str(), "edited by hand"), (cut, "cut off"), ("", "empty"), ("Hallo", "something else")] {
            assert!(parse_zone(text, &id).is_err(), "{what}");
            let folder = temp_folder(&what.replace(' ', "-"));
            std::fs::write(folder.join("zone-1.txt"), text).unwrap();
            let mut s = SafetyStage::load(SafetyConfig::default(), id.clone(), None, &folder);
            assert!(s.zone_problem().is_some(), "{what}");
            assert!(!s.zone_approved(), "{what}");
            let frame = s.apply(circle(300, 0.5));
            assert_eq!(frame.report().status, SafetyStatus::ZoneBroken, "{what}");
            assert!(frame.points().iter().all(|p| !p.is_lit()), "{what}: dark");
            assert!(frame.cleared_for.is_none(), "{what}");

            // A human setting the zone again repairs it.
            s.config.blackout = true;
            s.change_zone(&request(&id, WALL)).unwrap();
            assert!(s.zone_problem().is_none());
            assert_eq!(SafetyStage::load(SafetyConfig::default(), id.clone(), None, &folder).zone(), WALL);
            std::fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn a_zone_that_cannot_be_stored_is_not_taken() {
        // The store's folder is a file: nothing can be written below it.
        let blocker = std::env::temp_dir().join(format!("endlaser-test-{}-blocked", std::process::id()));
        std::fs::write(&blocker, "x").unwrap();
        let mut s = SafetyStage::load(dark_config(), LaserId::first(), None, &blocker.join("endlaser"));
        assert_eq!(s.change_zone(&request(&LaserId::first(), WALL)), Err(vec![ZoneBlocker::NotStored]));
        assert_eq!(s.zone(), Zone::STANDARD);
        assert!(!s.zone_approved());
        std::fs::remove_file(blocker).unwrap();
    }
}
