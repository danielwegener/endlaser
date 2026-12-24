//! Output to real LaserCubes over the network (UDP).
//!
//! Written after "UDP DAC Streaming Protocol Specification v1.0" by Wicked
//! Lasers (29 April 2026, laseros.com), which covers WiFiCube and WiFiCube
//! Ultra MK2. This is the only file that talks to the network, apart from
//! `src/lrclib.rs`, which fetches lyrics.
//!
//! It gets nothing but `SafeFrame`s, and out of those only the points for the
//! very device whose zone a human has approved. It never moves or brightens a
//! point. All it does on its own is switch points off.
//!
//! The specification does not say what a LaserCube does when no more data
//! comes. So this file assumes the worst: it stays where it is, with the
//! light it had last. Hence:
//! - Every packet ends with a dark point. Whenever the stream breaks off, by
//!   a pulled cable, a crash or a lost packet, the last point is a dark one.
//! - No new picture for a moment (the app hangs): dark, output off.
//! - Blackout: output off and the laser's buffer emptied at once, instead of
//!   playing what is still in it.
//! - No answer, another device at the same address, or too hot: dark, and it
//!   stays dark until a human connects again.
//! - Output off is repeated, because a single packet can get lost.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::laser::{POINTS_PER_SECOND, Point};
use crate::safety::{DeviceId, LaserOutput, SafeFrame, SafetyStatus};

const ALIVE_PORT: u16 = 45456;
const COMMAND_PORT: u16 = 45457;
const DATA_PORT: u16 = 45458;

const GET_ALIVE: u8 = 0x27;
const GET_FULL_INFO: u8 = 0x77;
const ENABLE_BUFFER_REPLY: u8 = 0x78;
const SET_OUTPUT: u8 = 0x80;
const SET_RATE: u8 = 0x82;
const RING_FREE: u8 = 0x8a;
const CLEAR_BUFFER: u8 = 0x8d;
const SAMPLE_DATA: u8 = 0xa9;

/// Points in one packet, the dark one at its end included.
const PACKET: usize = 140;
/// Points kept waiting in the laser: 50 ms, as the manufacturer recommends.
const TARGET: usize = 1500;
/// Dark points at the start of a stream, while the mirrors find their way.
const DARK_START: usize = 64;
/// Pictures waiting here at most. More would only delay the show.
const MAX_WAITING: usize = 4;

/// Without a new picture for this long, the app hangs: dark.
const PICTURE_TIMEOUT: Duration = Duration::from_millis(250);
/// Points sent, but no word from the laser for this long: stop sending.
const REPLY_TIMEOUT: Duration = Duration::from_millis(400);
/// No answer at all for this long: the connection is lost.
const LINK_TIMEOUT: Duration = Duration::from_secs(3);
const ASK_EVERY: Duration = Duration::from_millis(500);
const REPEAT_OFF: Duration = Duration::from_millis(100);
/// Time for the last "off" to arrive before the laser is asked whether its
/// buffer is empty.
const SETTLE: Duration = Duration::from_millis(40);
/// So often the laser may leave points unanswered in a row.
const MAX_BLIND: u32 = 3;

/// Set once, when the program ends.
static STOP_ALL: AtomicBool = AtomicBool::new(false);

/// Switches every laser off, for good, and waits until that is sent. For the
/// end of the program, also when it is stopped from outside (Ctrl+C).
pub fn stop_all() {
    STOP_ALL.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(250));
}

/// What a LaserCube says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub model: String,
    pub firmware: (u8, u8),
    pub output: bool,
    pub too_hot: bool,
    /// Points per second, now and at most.
    pub rate: u32,
    pub max_rate: u32,
    /// Points its buffer holds, and how many of these places are free.
    pub buffer: usize,
    pub free: usize,
    /// Percent; None while it charges.
    pub battery: Option<u8>,
    pub celsius: i8,
}

/// A LaserCube found in the network.
#[derive(Clone, Debug, PartialEq)]
pub struct Cube {
    pub device: DeviceId,
    pub address: Ipv4Addr,
    pub info: Info,
    ports: (u16, u16),
}

fn u16_at(data: &[u8], at: usize) -> usize {
    u16::from_le_bytes([data[at], data[at + 1]]) as usize
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// Reads the answer to `GET_FULL_INFO`; None if it is not a sound one.
fn read_info(data: &[u8]) -> Option<(DeviceId, Info)> {
    // Opcode, success, version 0 of the layout.
    if data.len() < 64 || data[..3] != [GET_FULL_INFO, 0, 0] {
        return None;
    }
    let device = DeviceId(data[26..32].try_into().ok()?);
    if device.0 == [0; 6] {
        return None; // cannot be told from other devices
    }
    let firmware = (data[3], data[4]);
    // Up to firmware 0.12 the flags were in other places.
    let hot_bit = if firmware >= (0, 13) { 1 << 3 } else { 1 << 5 };
    let name = &data[38..63];
    let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
    let model: String = String::from_utf8_lossy(name).chars().filter(|c| !c.is_control()).collect();
    let info = Info {
        model: if model.trim().is_empty() { "LaserCube".into() } else { model.trim().into() },
        firmware,
        output: data[5] & 1 != 0,
        too_hot: data[5] & hot_bit != 0,
        rate: u32_at(data, 10),
        max_rate: u32_at(data, 14),
        buffer: u16_at(data, 21),
        free: u16_at(data, 19),
        battery: (data[23] <= 100).then_some(data[23]),
        celsius: data[24] as i8,
    };
    (info.max_rate > 0 && info.buffer > PACKET).then_some((device, info))
}

/// Looks for LaserCubes in the network for about a second. `also` is an
/// address to ask directly, for networks that do not pass on broadcasts, or
/// nothing.
/// Only asks questions; no laser changes anything because of it.
pub fn search(also: &str) -> Result<Vec<Cube>, String> {
    let also = match also.trim() {
        "" => None,
        text => Some(text.parse().map_err(|_| "Das ist keine Adresse. Beispiel: 192.168.1.50")?),
    };
    ask_around(also).map_err(|e| format!("Die Suche ging nicht: {e}"))
}

fn ask_around(also: Option<Ipv4Addr>) -> std::io::Result<Vec<Cube>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(50)))?;

    // 192.168.4.1 is a LaserCube that runs its own WiFi.
    let mut targets = vec![Ipv4Addr::BROADCAST, Ipv4Addr::new(192, 168, 4, 1)];
    targets.extend(also);
    for ip in own_addresses() {
        let [a, b, c, _] = ip.octets();
        targets.push(Ipv4Addr::new(a, b, c, 255));
    }
    targets.sort();
    targets.dedup();

    let mut cubes: Vec<Cube> = Vec::new();
    let mut reply = [0u8; 256];
    for _ in 0..3 {
        for &ip in &targets {
            // Some of these may not be reachable from here; that is fine.
            socket.send_to(&[GET_FULL_INFO], (ip, COMMAND_PORT)).ok();
            socket.send_to(&[GET_ALIVE], (ip, ALIVE_PORT)).ok();
        }
        let until = Instant::now() + Duration::from_millis(400);
        while Instant::now() < until {
            let Ok((len, from)) = socket.recv_from(&mut reply) else { continue };
            let std::net::IpAddr::V4(address) = from.ip() else { continue };
            if from.port() == ALIVE_PORT && reply[..len].first() == Some(&GET_ALIVE) {
                socket.send_to(&[GET_FULL_INFO], (address, COMMAND_PORT)).ok();
            } else if from.port() == COMMAND_PORT
                && let Some((device, info)) = read_info(&reply[..len])
                && !cubes.iter().any(|c| c.device == device)
            {
                cubes.push(Cube { device, address, info, ports: (COMMAND_PORT, DATA_PORT) });
            }
        }
    }
    cubes.sort_by_key(|c| c.device.0);
    Ok(cubes)
}

/// This computer's addresses, as far as they lead somewhere. Asking the
/// system for the way to an address sends nothing.
fn own_addresses() -> Vec<Ipv4Addr> {
    let ways = [[192, 168, 4, 1], [192, 168, 0, 1], [192, 168, 1, 1], [10, 0, 0, 1], [172, 16, 0, 1], [169, 254, 1, 1]];
    let mut found: Vec<Ipv4Addr> = ways
        .iter()
        .filter_map(|&way| {
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
            socket.connect((Ipv4Addr::from(way), 9)).ok()?;
            match socket.local_addr().ok()?.ip() {
                std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
                _ => None,
            }
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// How a connected laser is doing, for the screen.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkState {
    Connecting,
    /// Connected, output off: blackout, no approved zone, or no pictures.
    Dark,
    Playing,
    /// Given up. Only a human connects again.
    Failed(String),
}

type Sample = [u8; 10];

/// A picture as the laser reads it, and how many points have to stay dark
/// after a gap in the stream.
struct Picture {
    samples: Vec<Sample>,
    dark_after_gap: usize,
}

#[derive(Default)]
struct Mail {
    waiting: VecDeque<Picture>,
    /// When the last picture came. None: dark.
    last: Option<Instant>,
}

impl Mail {
    fn put(&mut self, frame: &SafeFrame, device: &DeviceId, now: Instant) {
        match frame.laser_points(device) {
            Some(points) if frame.report().status == SafetyStatus::Ok && !points.is_empty() => {
                while self.waiting.len() >= MAX_WAITING {
                    self.waiting.pop_front();
                }
                self.waiting.push_back(Picture { samples: points.iter().map(sample).collect(), dark_after_gap: frame.dark_after_gap() });
                self.last = Some(now);
            }
            // Blackout, a blocked beam, no approved zone, another device.
            _ => *self = Self::default(),
        }
    }
}

struct Shared {
    mail: Mutex<Mail>,
    stop: AtomicBool,
    state: Mutex<(LinkState, Info)>,
}

/// One connected LaserCube. A thread of its own keeps it supplied. When this
/// goes away, for whatever reason, the laser is switched off.
pub struct CubeOutput {
    device: DeviceId,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl CubeOutput {
    /// Connects, dark. Light comes with the first safe frame that may.
    pub fn connect(cube: &Cube) -> std::io::Result<Self> {
        let link = Link::open(cube)?;
        let shared = Arc::new(Shared {
            mail: Mutex::new(Mail::default()),
            stop: AtomicBool::new(false),
            state: Mutex::new((LinkState::Connecting, cube.info.clone())),
        });
        let for_worker = shared.clone();
        let worker = std::thread::Builder::new().name(format!("laser {}", cube.device)).spawn(move || work(link, &for_worker))?;
        Ok(Self { device: cube.device, shared, worker: Some(worker) })
    }

    pub fn device(&self) -> DeviceId {
        self.device
    }

    pub fn state(&self) -> LinkState {
        // A worker that is gone without saying why has crashed.
        let state = self.shared.state.lock().0.clone();
        let gone = self.worker.as_ref().is_none_or(|w| w.is_finished());
        if gone && !matches!(state, LinkState::Failed(_)) { LinkState::Failed("Die Ausgabe wurde beendet.".into()) } else { state }
    }

    pub fn info(&self) -> Info {
        self.shared.state.lock().1.clone()
    }
}

impl LaserOutput for CubeOutput {
    fn send(&mut self, frame: &SafeFrame) -> anyhow::Result<()> {
        if let LinkState::Failed(why) = self.state() {
            anyhow::bail!(why);
        }
        self.shared.mail.lock().put(frame, &self.device, Instant::now());
        Ok(())
    }
}

impl Drop for CubeOutput {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            worker.join().ok(); // it switches the laser off on its way out
        }
    }
}

/// Five numbers of 12 bits: x, y, red, green, blue.
fn sample(p: &Point) -> Sample {
    // 0x800 is the middle. Rounding moves a point by 1/8000 of the width at
    // most, far less than the mirrors are off by themselves.
    let place = |v: f32| (2048.0 + (v.clamp(-1.0, 1.0) * 2047.0).round()) as u16;
    let light = |v: f32| if v.is_finite() { (v.clamp(0.0, 1.0) * 4095.0) as u16 } else { 0 };
    let mut out = [0; 10];
    for (i, v) in [place(p.x), place(p.y), light(p.color.r), light(p.color.g), light(p.color.b)].into_iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// The same place without light.
fn dark(mut s: Sample) -> Sample {
    s[4..].fill(0);
    s
}

fn work(mut link: Link, shared: &Shared) {
    // `link` switches the laser off when it is dropped, also in a panic.
    while !shared.stop.load(Ordering::SeqCst) && !STOP_ALL.load(Ordering::SeqCst) {
        let state = match link.step(&shared.mail, Instant::now()) {
            Ok(state) => state,
            Err(why) => LinkState::Failed(why),
        };
        let failed = matches!(state, LinkState::Failed(_));
        *shared.state.lock() = (state, link.info.clone());
        if failed {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// One of the two ways to a laser. The tests put a laser made of software at
/// the other end.
trait Wire: Send {
    fn send(&self, bytes: &[u8]);
    /// One waiting datagram, or None if there is none.
    fn receive(&self, into: &mut [u8]) -> Option<usize>;
}

impl Wire for UdpSocket {
    /// Errors do not matter here: whatever is wrong with the way to the
    /// laser shows in its missing answers.
    fn send(&self, bytes: &[u8]) {
        UdpSocket::send(self, bytes).ok();
    }

    fn receive(&self, into: &mut [u8]) -> Option<usize> {
        loop {
            match self.recv(into) {
                Ok(len) => return Some(len),
                // "Nobody listens there": reported once for a packet sent
                // earlier. Behind it there may still be answers.
                Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset) => {}
                Err(_) => return None,
            }
        }
    }
}

/// The connection to one laser, as its thread sees it.
struct Link {
    device: DeviceId,
    info: Info,
    commands: Box<dyn Wire>,
    data: Box<dyn Wire>,
    rate: u32,
    /// The device itself has confirmed who it is and the rate that was set.
    ready: bool,
    playing: bool,
    /// Switched off because the replies stopped; ends with the next answer.
    blind: bool,
    /// How often that happened without a single reply in between.
    blinded: u32,
    /// When the laser was asked whether its buffer is empty, and its yes.
    asked_empty: Option<Instant>,
    empty: bool,
    last_answer: Instant,
    last_ask: Option<Instant>,
    last_off: Option<Instant>,
    /// Since when points have gone unanswered.
    unanswered: Option<Instant>,
    number: u8,
    /// Packets sent and not yet confirmed: their number and points.
    under_way: VecDeque<(u8, usize)>,
    /// Points waiting in the laser, estimated between its replies.
    queued: f32,
    counted: Instant,
    current: Picture,
    at: usize,
    /// Points that stay dark from here on.
    keep_dark: usize,
}

impl Link {
    fn open(cube: &Cube) -> std::io::Result<Self> {
        let socket = |port: u16| -> std::io::Result<UdpSocket> {
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
            // Connected: it hears this one address and nobody else.
            socket.connect(SocketAddrV4::new(cube.address, port))?;
            socket.set_nonblocking(true)?;
            Ok(socket)
        };
        Ok(Self::over(cube, Box::new(socket(cube.ports.0)?), Box::new(socket(cube.ports.1)?), Instant::now()))
    }

    fn over(cube: &Cube, commands: Box<dyn Wire>, data: Box<dyn Wire>, now: Instant) -> Self {
        Self {
            device: cube.device,
            info: cube.info.clone(),
            commands,
            data,
            rate: POINTS_PER_SECOND.min(cube.info.max_rate),
            ready: false,
            playing: false,
            blind: false,
            blinded: 0,
            asked_empty: None,
            empty: false,
            last_answer: now,
            last_ask: None,
            last_off: None,
            unanswered: None,
            number: 0,
            under_way: VecDeque::new(),
            queued: 0.0,
            counted: now,
            current: Picture { samples: Vec::new(), dark_after_gap: 0 },
            at: 0,
            keep_dark: 0,
        }
    }

    fn command(&self, bytes: &[u8]) {
        self.commands.send(bytes);
    }

    /// One round: listen, check, and send what the laser needs next.
    fn step(&mut self, mail: &Mutex<Mail>, now: Instant) -> Result<LinkState, String> {
        self.listen(now)?;
        if now.duration_since(self.last_answer) > LINK_TIMEOUT {
            return Err("Der Laser antwortet nicht mehr.".into());
        }
        if self.last_ask.is_none_or(|t| now.duration_since(t) >= ASK_EVERY) {
            self.last_ask = Some(now);
            if !self.ready {
                self.command(&[ENABLE_BUFFER_REPLY, 1]);
                let [a, b, c, d] = self.rate.to_le_bytes();
                self.command(&[SET_RATE, a, b, c, d]);
            }
            self.command(&[GET_FULL_INFO]);
        }

        if self.unanswered.is_some_and(|t| now.duration_since(t) > REPLY_TIMEOUT) {
            self.unanswered = None;
            self.blind = true;
            self.blinded += 1;
            if self.blinded >= MAX_BLIND {
                return Err("Der Laser bestätigt die Bildpunkte nicht.".into());
            }
        }
        let fresh = mail.lock().last.is_some_and(|t| now.duration_since(t) <= PICTURE_TIMEOUT);
        if !(self.ready && fresh && !self.blind) {
            // Nothing old may play when it goes on.
            mail.lock().waiting.clear();
            self.off(now);
            return Ok(if self.ready { LinkState::Dark } else { LinkState::Connecting });
        }

        if !self.playing {
            if mail.lock().waiting.is_empty() {
                return Ok(LinkState::Dark);
            }
            // Commands and points take separate ways, so a late "empty the
            // buffer" could swallow the dark points at the start. The laser
            // has to say first that it is done.
            if !self.empty {
                let settled = self.last_off.is_none_or(|t| now.duration_since(t) >= SETTLE);
                if settled && self.asked_empty.is_none_or(|t| now.duration_since(t) >= SETTLE) {
                    self.asked_empty = Some(now);
                    self.command(&[GET_FULL_INFO]);
                }
                return Ok(LinkState::Dark);
            }
            self.playing = true;
            // Answered. Left open, every later answer would empty the buffer.
            self.asked_empty = None;
            self.queued = 0.0;
            self.counted = now;
            self.under_way.clear();
            self.current.samples.clear();
            self.keep_dark = DARK_START;
        }
        self.drain(now);
        let target = TARGET.min(self.info.buffer / 2);
        // Points the network holds back arrive all at once later. The laser
        // must never have more than the target then, so no more than that may
        // be under way.
        while self.queued as usize + PACKET <= target && self.under_way.iter().map(|(_, n)| n).sum::<usize>() + PACKET <= target {
            self.send_packet(mail, now);
        }
        Ok(LinkState::Playing)
    }

    fn listen(&mut self, now: Instant) -> Result<(), String> {
        let mut reply = [0u8; 256];
        while let Some(len) = self.commands.receive(&mut reply) {
            let Some((device, info)) = read_info(&reply[..len]) else { continue };
            if device != self.device {
                return Err("Unter dieser Adresse antwortet jetzt ein anderer Laser.".into());
            }
            if info.too_hot {
                return Err("Der Laser ist zu heiß.".into());
            }
            self.last_answer = now;
            self.blind = false;
            // The mirrors must not run faster than asked, so wait for that.
            // The laser itself nudges its clock a little.
            self.ready = info.rate.abs_diff(self.rate) <= self.rate / 20;
            if self.asked_empty.is_some() {
                self.empty = info.free >= info.buffer;
                if !self.empty {
                    self.command(&[CLEAR_BUFFER]);
                }
            }
            self.info = info;
        }
        while let Some(len) = self.data.receive(&mut reply) {
            if len == 4 && reply[0] == RING_FREE {
                self.unanswered = None;
                self.blinded = 0;
                // What the laser had then, and what was sent since.
                if let Some(at) = self.under_way.iter().position(|(n, _)| *n == reply[1]) {
                    self.under_way.drain(..=at);
                    let there = self.info.buffer.saturating_sub(u16_at(&reply, 2));
                    self.queued = (there + self.under_way.iter().map(|(_, n)| n).sum::<usize>()) as f32;
                    self.counted = now;
                }
            }
        }
        Ok(())
    }

    /// Counts what the laser has played since the last look.
    fn drain(&mut self, now: Instant) {
        let played = now.saturating_duration_since(self.counted).as_secs_f32() * self.rate as f32;
        self.queued = (self.queued - played).max(0.0);
        self.counted = now;
    }

    /// Output off, buffer empty. No points are sent from here on: any would
    /// switch the output on again.
    fn off(&mut self, now: Instant) {
        if self.playing || self.last_off.is_none_or(|t| now.duration_since(t) >= REPEAT_OFF) {
            self.last_off = Some(now);
            self.playing = false;
            self.unanswered = None;
            self.asked_empty = None;
            self.empty = false;
            // In this order: first the light, then what is waiting. An empty
            // buffer with the output still on could mean a standing beam.
            self.command(&[SET_OUTPUT, 0]);
            self.command(&[SET_OUTPUT, 0]);
            self.command(&[CLEAR_BUFFER]);
        }
    }

    fn send_packet(&mut self, mail: &Mutex<Mail>, now: Instant) {
        let mut packet = Vec::with_capacity(4 + PACKET * 10);
        packet.extend([SAMPLE_DATA, 0, self.number, 0]);
        let mut last = None;
        for i in 0..PACKET - 1 {
            if self.at >= self.current.samples.len() {
                // The next picture, or the same once more.
                if let Some(next) = mail.lock().waiting.pop_front() {
                    self.current = next;
                }
                self.at = 0;
            }
            // The packet before this one may get lost. Where that matters,
            // each one starts dark until the mirrors have caught up.
            if i == 0 {
                self.keep_dark = self.keep_dark.max(self.current.dark_after_gap);
            }
            let Some(&point) = self.current.samples.get(self.at) else { return };
            self.at += 1;
            let point = if self.keep_dark > 0 { dark(point) } else { point };
            self.keep_dark = self.keep_dark.saturating_sub(1);
            packet.extend(point);
            last = Some(point);
        }
        // Whatever happens next, the laser's last point is a dark one.
        packet.extend(dark(last.unwrap_or_default()));

        self.data.send(&packet);
        self.under_way.push_back((self.number, PACKET));
        while self.under_way.len() > 64 {
            self.under_way.pop_front();
        }
        self.unanswered = self.unanswered.or(Some(now));
        self.number = self.number.wrapping_add(1);
        self.queued += PACKET as f32;
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        for _ in 0..4 {
            self.command(&[SET_OUTPUT, 0]);
            self.command(&[CLEAR_BUFFER]);
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

#[cfg(test)]
#[path = "lasercube_tests.rs"]
mod tests;
