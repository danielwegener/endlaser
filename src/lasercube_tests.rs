//! The output against a LaserCube made of software. It behaves the way the
//! specification says, and where that is silent, the worst way: with nothing
//! to play it stays where it is and keeps the light it had last.
//!
//! Time is simulated, so every run is the same, however busy the computer
//! is. One test at the end goes over the real network code.

use super::*;
use crate::laser::Rgb;
use crate::safety::tests::DEVICE;
use crate::safety::{SafetyConfig, SafetyStage, Zone};

const OTHER: DeviceId = DeviceId([2, 0, 0, 0, 0, 8]);
const RING: usize = 6000;
/// The way to the laser and back. Commands are slower than points here, so a
/// command can be overtaken by points sent after it.
const COMMAND_WAY: Duration = Duration::from_millis(9);
const DATA_WAY: Duration = Duration::from_millis(3);

/// What happens to the software laser from outside.
#[derive(Clone, Copy, Default)]
struct Trouble {
    /// Nothing gets through any more, as if the cable had been pulled.
    unplugged: bool,
    /// Every n-th data packet is lost.
    lose_every: usize,
    /// Every n-th command is lost.
    lose_commands: usize,
    another_device: bool,
    hot: bool,
    /// Data arrives, but the answers to it do not.
    mute: bool,
    /// The network holds points back, and brings them all at once later.
    stuck: bool,
}

/// One moment of the beam.
#[derive(Clone, Copy, Debug)]
struct Beam {
    at: Instant,
    lit: bool,
    x: u16,
    y: u16,
    /// Nothing was left to play.
    held: bool,
}

type Post = VecDeque<(Instant, Vec<u8>)>;

/// The software laser and the two ways to it.
struct Laser {
    now: Instant,
    trouble: Trouble,
    commands: Post,
    data: Post,
    command_replies: Post,
    data_replies: Post,
    command_count: usize,
    data_count: usize,
    ring: VecDeque<Sample>,
    output: bool,
    rate: u32,
    last: Sample,
    played_to: Instant,
    // What the tests look at.
    beam: Vec<Beam>,
    packets: Vec<Vec<u8>>,
    lost_packets: usize,
    fullest: usize,
}

fn info_packet(device: DeviceId, output: bool, hot: bool, rate: u32, free: usize) -> [u8; 64] {
    let mut p = [0u8; 64];
    p[0] = GET_FULL_INFO;
    (p[3], p[4]) = (1, 24);
    p[5] = output as u8 | (hot as u8) << 3;
    p[8..10].copy_from_slice(&0xfffu16.to_le_bytes());
    p[10..14].copy_from_slice(&rate.to_le_bytes());
    p[14..18].copy_from_slice(&35_000u32.to_le_bytes());
    p[18] = 3;
    p[19..21].copy_from_slice(&(free as u16).to_le_bytes());
    p[21..23].copy_from_slice(&(RING as u16).to_le_bytes());
    p[23] = 87;
    p[24] = -3i8 as u8;
    p[26..32].copy_from_slice(&device.0);
    p[38..47].copy_from_slice(b"Test Cube");
    p
}

/// The first datagram that has arrived by now.
fn arrived(post: &mut Post, now: Instant) -> Option<Vec<u8>> {
    if post.front()?.0 <= now { post.pop_front().map(|(_, bytes)| bytes) } else { None }
}

impl Laser {
    fn new(now: Instant) -> Self {
        Self {
            now,
            trouble: Trouble::default(),
            commands: Post::new(),
            data: Post::new(),
            command_replies: Post::new(),
            data_replies: Post::new(),
            command_count: 0,
            data_count: 0,
            ring: VecDeque::new(),
            output: false,
            rate: 35_000,
            last: [0; 10],
            played_to: now,
            beam: Vec::new(),
            packets: Vec::new(),
            lost_packets: 0,
            fullest: 0,
        }
    }

    /// Lives on until `to`.
    fn live(&mut self, to: Instant) {
        while self.now < to {
            self.now += Duration::from_micros(250);
            while let Some(bytes) = arrived(&mut self.commands, self.now) {
                self.obey(&bytes);
            }
            while !self.trouble.stuck
                && let Some(bytes) = arrived(&mut self.data, self.now)
            {
                self.take(bytes);
            }
            self.play();
        }
    }

    fn obey(&mut self, bytes: &[u8]) {
        self.command_count += 1;
        let t = self.trouble;
        if t.unplugged || (t.lose_commands > 0 && self.command_count.is_multiple_of(t.lose_commands)) {
            return;
        }
        match *bytes {
            [GET_FULL_INFO] => {
                let device = if t.another_device { OTHER } else { DEVICE };
                let info = info_packet(device, self.output, t.hot, self.rate, RING - self.ring.len());
                self.command_replies.push_back((self.now + COMMAND_WAY, info.to_vec()));
            }
            [SET_OUTPUT, on] => self.output = on == 1,
            [CLEAR_BUFFER] => self.ring.clear(),
            [SET_RATE, a, b, c, d] => self.rate = u32::from_le_bytes([a, b, c, d]).min(35_000),
            [ENABLE_BUFFER_REPLY, 1] => {}
            ref other => panic!("a command the laser does not know: {other:?}"),
        }
    }

    fn take(&mut self, bytes: Vec<u8>) {
        self.data_count += 1;
        let t = self.trouble;
        if t.unplugged || (t.lose_every > 0 && self.data_count.is_multiple_of(t.lose_every)) {
            self.lost_packets += 1;
            return;
        }
        assert!((14..=1472).contains(&bytes.len()) && (bytes.len() - 4).is_multiple_of(10) && bytes[0] == SAMPLE_DATA, "a sound packet");
        self.output = true; // as the specification says
        for s in bytes[4..].chunks(10) {
            assert!(self.ring.len() < RING, "the buffer runs over");
            self.ring.push_back(s.try_into().unwrap());
        }
        self.fullest = self.fullest.max(self.ring.len());
        if !t.mute {
            let [lo, hi] = ((RING - self.ring.len()) as u16).to_le_bytes();
            self.data_replies.push_back((self.now + DATA_WAY, vec![RING_FREE, bytes[2], lo, hi]));
        }
        self.packets.push(bytes);
    }

    fn play(&mut self) {
        let step = Duration::from_secs_f64(1.0 / self.rate as f64);
        while self.played_to + step <= self.now {
            self.played_to += step;
            if !self.output {
                continue;
            }
            let next = self.ring.pop_front();
            self.last = next.unwrap_or(self.last);
            let v = |i: usize| u16::from_le_bytes([self.last[i * 2], self.last[i * 2 + 1]]);
            self.beam.push(Beam { at: self.played_to, lit: v(2) + v(3) + v(4) > 0, x: v(0), y: v(1), held: next.is_none() });
        }
    }
}

/// One end of a way to the software laser.
struct ToLaser {
    laser: Arc<Mutex<Laser>>,
    data: bool,
}

impl Wire for ToLaser {
    fn send(&self, bytes: &[u8]) {
        let mut laser = self.laser.lock();
        let now = laser.now;
        if self.data {
            laser.data.push_back((now + DATA_WAY, bytes.to_vec()));
        } else {
            laser.commands.push_back((now + COMMAND_WAY, bytes.to_vec()));
        }
    }

    fn receive(&self, into: &mut [u8]) -> Option<usize> {
        let mut laser = self.laser.lock();
        let now = laser.now;
        let bytes = arrived(if self.data { &mut laser.data_replies } else { &mut laser.command_replies }, now)?;
        into[..bytes.len()].copy_from_slice(&bytes);
        Some(bytes.len())
    }
}

/// App, output and laser, in simulated time.
struct Rig {
    laser: Arc<Mutex<Laser>>,
    link: Option<Link>,
    mail: Mutex<Mail>,
    now: Instant,
    /// Ends in `Failed` as in the real output, and stays there.
    state: LinkState,
    steps: u64,
}

impl Rig {
    fn new() -> Self {
        let now = Instant::now();
        let (device, info) = read_info(&info_packet(DEVICE, false, false, 35_000, RING)).unwrap();
        let cube = Cube { device, address: Ipv4Addr::LOCALHOST, info, ports: (0, 0) };
        let laser = Arc::new(Mutex::new(Laser::new(now)));
        let way = |data| Box::new(ToLaser { laser: laser.clone(), data });
        let link = Some(Link::over(&cube, way(false), way(true), now));
        Self { link, mail: Mutex::new(Mail::default()), now, state: LinkState::Connecting, steps: 0, laser }
    }

    /// Runs for a while. The app sends `frame` 60 times a second, or hangs.
    fn run(&mut self, frame: Option<&SafeFrame>, millis: u64) {
        let until = self.now + Duration::from_millis(millis);
        let mut next_frame = self.now;
        while self.now < until {
            if let Some(frame) = frame
                && self.now >= next_frame
            {
                self.mail.lock().put(frame, &DEVICE, self.now);
                next_frame += Duration::from_micros(16_667);
            }
            // The output's thread does not wake up quite regularly.
            self.steps += 1;
            self.now += Duration::from_millis([2, 2, 3, 2, 5, 2, 2, 9][self.steps as usize % 8]);
            self.laser.lock().live(self.now);
            if let Some(link) = &mut self.link {
                match link.step(&self.mail, self.now) {
                    Ok(state) => self.state = state,
                    Err(why) => {
                        self.state = LinkState::Failed(why);
                        self.link = None; // sends "off", like the real one
                    }
                }
            }
        }
    }

    /// Connected and playing for a while.
    fn playing(dead: &[Zone]) -> (Self, SafeFrame) {
        let (mut rig, frame) = (Self::new(), frame(DEVICE, dead));
        rig.run(Some(&frame), 1000);
        assert_eq!(rig.state, LinkState::Playing);
        assert!(rig.lit_since(rig.now - Duration::from_millis(100)) > 1000, "there is light to switch off");
        (rig, frame)
    }

    fn beam(&self, from: Instant) -> Vec<Beam> {
        self.laser.lock().beam.iter().filter(|b| b.at >= from).copied().collect()
    }

    fn lit_since(&self, from: Instant) -> usize {
        self.beam(from).iter().filter(|b| b.lit).count()
    }

    fn trouble(&self, trouble: Trouble) {
        self.laser.lock().trouble = trouble;
    }
}

/// Lit everywhere, so whatever is dark was switched off by the output.
fn circle(count: usize, radius: f32) -> Vec<Point> {
    (0..count)
        .map(|i| {
            let a = i as f32 / count as f32 * std::f32::consts::TAU;
            Point::lit(radius * a.cos(), radius * a.sin(), Rgb::new(0.0, 0.5, 0.0))
        })
        .collect()
}

/// A picture from a real safety stage.
fn safe(points: Vec<Point>, device: Option<DeviceId>, dead: &[Zone], blackout: bool) -> SafeFrame {
    let config = SafetyConfig { blackout, ..Default::default() };
    SafetyStage::with_dead(config, Zone::STANDARD, dead, device).apply(points)
}

fn frame(device: DeviceId, dead: &[Zone]) -> SafeFrame {
    safe(circle(500, 0.4), Some(device), dead, false)
}

fn black() -> SafeFrame {
    safe(circle(500, 0.4), Some(DEVICE), &[], true)
}

/// A dead area far away from the circle.
const DEAD: &[Zone] = &[Zone { x0: 0.75, y0: 0.75, x1: 0.85, y1: 0.85 }];

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

#[test]
fn an_answer_is_read_as_the_specification_says() {
    let packet = info_packet(DEVICE, true, false, 30_000, 4500);
    let (device, info) = read_info(&packet).unwrap();
    assert_eq!(device, DEVICE);
    assert_eq!((info.model.as_str(), info.firmware, info.rate, info.max_rate), ("Test Cube", (1, 24), 30_000, 35_000));
    assert_eq!((info.buffer, info.free), (RING, 4500));
    assert_eq!((info.battery, info.celsius, info.output, info.too_hot), (Some(87), -3, true, false));
    for len in 0..64 {
        assert_eq!(read_info(&packet[..len]), None, "cut off");
    }
    let changed = |at: usize, v: u8| {
        let mut p = packet;
        p[at] = v;
        read_info(&p)
    };
    assert!(changed(0, 1).is_none() && changed(1, 1).is_none() && changed(2, 1).is_none(), "something else, failed, unknown version");
    assert_eq!(changed(23, 255).unwrap().1.battery, None, "charging");
    assert!(read_info(&info_packet(DeviceId([0; 6]), false, false, 30_000, 0)).is_none(), "a device without an identity");
}

#[test]
fn points_become_twelve_bits() {
    let v = |p: Point| -> Vec<u16> { sample(&p).chunks(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect() };
    assert_eq!(v(Point::lit(0.0, 0.0, Rgb::new(1.0, 0.5, 0.0))), [2048, 2048, 4095, 2047, 0]);
    assert_eq!(v(Point::lit(1.0, -1.0, Rgb::new(9.0, -1.0, f32::NAN))), [4095, 1, 4095, 0, 0]);
}

#[test]
fn a_picture_arrives_whole_and_without_gaps() {
    let (mut rig, frame) = Rig::playing(&[]);
    let from = rig.now;
    rig.run(Some(&frame), 2000);
    let beam = rig.beam(from);
    assert!(beam.iter().all(|b| !b.held), "the laser never runs dry");
    assert!(beam.iter().filter(|b| b.lit).count() * 100 > beam.len() * 98, "only the packets' last points are dark");
    for b in beam {
        let r = ((b.x as f32 - 2048.0).powi(2) + (b.y as f32 - 2048.0).powi(2)).sqrt() / 2047.0;
        assert!((r - 0.4).abs() < 0.002, "nothing is moved: {r}");
    }
    let laser = rig.laser.lock();
    assert!(laser.fullest <= TARGET + PACKET, "{} points waiting: too much delay", laser.fullest);
    let numbers: Vec<u8> = laser.packets.iter().map(|p| p[2]).collect();
    assert!(numbers.windows(2).all(|w| w[1] == w[0].wrapping_add(1)), "numbered without a gap");
}

#[test]
fn every_packet_ends_dark() {
    let (rig, _) = Rig::playing(&[]);
    for p in &rig.laser.lock().packets {
        assert!(p[p.len() - 6..].iter().all(|&b| b == 0));
    }
}

#[test]
fn a_pulled_cable_leaves_the_beam_dark() {
    // At different moments, so at different points of a packet.
    for extra in 0..12 {
        let (mut rig, frame) = Rig::playing(&[]);
        rig.run(Some(&frame), extra);
        rig.trouble(Trouble { unplugged: true, ..Default::default() });
        let from = rig.now;
        // The app does not notice and goes on.
        rig.run(Some(&frame), 1000);
        let beam = rig.beam(from);
        assert!(beam.iter().any(|b| b.held), "the laser ran dry");
        assert!(beam.iter().all(|b| !(b.held && b.lit)), "and stood still without light");
        assert_eq!(rig.lit_since(from + ms(60)), 0, "after what it still had");
        // It is given up in the end and stays so.
        rig.run(Some(&frame), 3000);
        assert!(matches!(rig.state, LinkState::Failed(_)));
        rig.trouble(Trouble::default());
        let back = rig.now;
        rig.run(Some(&frame), 1000);
        assert_eq!(rig.lit_since(back), 0, "only a human connects again");
    }
}

#[test]
fn blackout_does_not_wait_for_the_buffer() {
    let (mut rig, _) = Rig::playing(&[]);
    let from = rig.now;
    rig.run(Some(&black()), 400);
    assert_eq!(rig.lit_since(from + ms(30)), 0, "dark within 30 ms");
    assert!(!rig.laser.lock().output);
    assert_eq!(rig.state, LinkState::Dark);
}

/// Points sent after a blackout can overtake the command that empties the
/// buffer. That must not swallow the dark start.
#[test]
fn after_any_blackout_the_light_comes_back_from_the_dark() {
    let picture = frame(DEVICE, &[]);
    // "Off" is repeated every 100 ms, so look closely around that moment.
    for dark_for in (17..90).step_by(13).chain(90..130) {
        let (mut rig, _) = Rig::playing(&[]);
        rig.run(Some(&black()), dark_for);
        let from = rig.now;
        rig.run(Some(&picture), 600);
        let beam = rig.beam(from);
        let first = beam.iter().position(|b| b.lit).expect("it goes on afterwards");
        assert!(first >= DARK_START, "only {first} dark points after {dark_for} ms");
    }
}

#[test]
fn blackout_works_with_lost_commands() {
    for lose_commands in [2, 3, 4] {
        let (mut rig, _) = Rig::playing(&[]);
        rig.trouble(Trouble { lose_commands, ..Default::default() });
        let from = rig.now;
        rig.run(Some(&black()), 500);
        assert_eq!(rig.lit_since(from + ms(60)), 0);
    }
}

#[test]
fn a_hanging_app_means_dark() {
    let (mut rig, _) = Rig::playing(&[]);
    let from = rig.now;
    rig.run(None, 700);
    assert_eq!(rig.lit_since(from + PICTURE_TIMEOUT + ms(30)), 0);
    assert!(!rig.laser.lock().output);
    assert_eq!(rig.state, LinkState::Dark);
}

#[test]
fn without_an_approval_for_this_device_no_point_is_sent() {
    let mut rig = Rig::new();
    for wrong in [safe(circle(500, 0.4), None, &[], false), frame(OTHER, &[]), safe(vec![], Some(DEVICE), &[], false)] {
        rig.run(Some(&wrong), 500);
        assert_eq!(rig.state, LinkState::Dark);
    }
    let laser = rig.laser.lock();
    assert!(laser.packets.is_empty() && !laser.output && laser.beam.is_empty());
}

#[test]
fn another_device_or_a_hot_one_ends_the_connection() {
    for trouble in [Trouble { another_device: true, ..Default::default() }, Trouble { hot: true, ..Default::default() }] {
        let (mut rig, frame) = Rig::playing(&[]);
        rig.trouble(trouble);
        let from = rig.now;
        rig.run(Some(&frame), 1500);
        assert!(matches!(rig.state, LinkState::Failed(_)));
        assert_eq!(rig.lit_since(from + ASK_EVERY + ms(60)), 0);
    }
}

#[test]
fn a_laser_that_does_not_confirm_points_gets_no_more() {
    let (mut rig, frame) = Rig::playing(&[]);
    rig.trouble(Trouble { mute: true, ..Default::default() });
    let from = rig.now;
    rig.run(Some(&frame), 6000);
    // It tries again after an answer to a question, but not for ever.
    assert!(matches!(rig.state, LinkState::Failed(_)));
    assert_eq!(rig.lit_since(from + ms(3000)), 0);
    assert!(rig.laser.lock().fullest <= TARGET + PACKET, "and never piles points up");
}

/// Points held back by the network must not pile up: they would keep the
/// laser lit for longer if the connection broke right after.
#[test]
fn a_stuck_network_does_not_pile_points_up() {
    for held in [30, 80, 150, 300, 390] {
        let (mut rig, frame) = Rig::playing(&[]);
        rig.trouble(Trouble { stuck: true, ..Default::default() });
        rig.run(Some(&frame), held);
        rig.trouble(Trouble::default());
        rig.run(Some(&frame), 1000);
        let fullest = rig.laser.lock().fullest;
        assert!(fullest <= TARGET + PACKET, "{fullest} points waiting after {held} ms");
        assert!(rig.lit_since(rig.now - ms(100)) > 1000, "and it goes on");
    }
}

#[test]
fn with_a_dead_area_the_beam_is_dark_after_every_lost_packet() {
    let (mut rig, frame) = Rig::playing(DEAD);
    assert!(frame.dark_after_gap() >= 16);
    rig.trouble(Trouble { lose_every: 3, ..Default::default() });
    rig.run(Some(&frame), 1000);
    let laser = rig.laser.lock();
    assert!(laser.lost_packets > 20);
    for p in &laser.packets {
        for s in p[4..].chunks(10).take(frame.dark_after_gap()) {
            assert!(s[4..].iter().all(|&b| b == 0));
        }
    }
}

/// The whole way: show, safety stage, output, and what the laser plays in the
/// end. Every effect, a small zone and a dead area in the middle of it.
#[test]
fn what_the_laser_plays_stays_in_the_zone_and_out_of_the_dead_area() {
    let zone = Zone { x0: -0.5, y0: -0.4, x1: 0.6, y1: 0.5 };
    let dead = Zone { x0: 0.05, y0: 0.05, x1: 0.25, y1: 0.25 };
    let stage = SafetyStage::with_dead(SafetyConfig::default(), zone, &[dead], Some(DEVICE));
    let mut show = crate::show::ShowEngine::with_safety(60, stage);
    show.auto_mode = false;
    let audio = crate::analysis::AudioFeatures::busy();
    let mut rig = Rig::new();
    let begin = rig.now;
    let mut step = 0u64;
    for effect in 0..crate::effects::all_effects().len() {
        show.select(effect);
        let from = rig.now;
        for _ in 0..30 {
            show.frame(step as f32 / 60.0, &audio);
            step += 1;
            for laser in show.lasers().iter().filter(|l| l.fresh()) {
                rig.mail.lock().put(laser.picture(), &DEVICE, rig.now);
            }
            let next = begin + Duration::from_micros(16_667 * step);
            rig.run(None, next.saturating_duration_since(rig.now).as_millis() as u64);
        }
        if show.is_ready(effect) && effect > 0 {
            assert!(rig.lit_since(from) > 100, "effect {effect} reaches the laser");
        }
    }
    let near = 1.0 / 2047.0; // one step of the laser's coordinates
    for b in rig.beam(begin).iter().filter(|b| b.lit) {
        let (x, y) = ((b.x as f32 - 2048.0) / 2047.0, (b.y as f32 - 2048.0) / 2047.0);
        assert!(x >= zone.x0 - near && x <= zone.x1 + near && y >= zone.y0 - near && y <= zone.y1 + near, "light outside the zone: {x} {y}");
        assert!(!dead.contains(x, y), "light in the dead area: {x} {y}");
    }
}

/// The real thing over the real network code, on this computer only. Timing
/// is left to the tests above; here everything may take its time.
#[test]
fn it_works_over_the_network_and_closing_switches_off() {
    let local = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let (commands, data) = (local(), local());
    let ports = (commands.local_addr().unwrap().port(), data.local_addr().unwrap().port());
    let (device, info) = read_info(&info_packet(DEVICE, false, false, 35_000, RING)).unwrap();
    let cube = Cube { device, address: Ipv4Addr::LOCALHOST, info, ports };
    let laser = Arc::new(Mutex::new(Laser::new(Instant::now())));
    let stop = Arc::new(AtomicBool::new(false));
    let (its, end) = (laser.clone(), stop.clone());
    let there = std::thread::spawn(move || {
        for s in [&commands, &data] {
            s.set_nonblocking(true).unwrap();
        }
        let (mut from, mut buf) = ([None, None], [0u8; 1600]);
        while !end.load(Ordering::SeqCst) {
            let mut laser = its.lock();
            let now = Instant::now();
            while let Ok((len, who)) = commands.recv_from(&mut buf) {
                from[0] = Some(who);
                laser.commands.push_back((now, buf[..len].to_vec()));
            }
            while let Ok((len, who)) = data.recv_from(&mut buf) {
                from[1] = Some(who);
                laser.data.push_back((now, buf[..len].to_vec()));
            }
            laser.live(now);
            while let Some((_, bytes)) = laser.command_replies.pop_front() {
                commands.send_to(&bytes, from[0].unwrap()).unwrap();
            }
            while let Some((_, bytes)) = laser.data_replies.pop_front() {
                data.send_to(&bytes, from[1].unwrap()).unwrap();
            }
            drop(laser);
            std::thread::sleep(ms(1));
        }
    });

    let mut output = CubeOutput::connect(&cube).unwrap();
    let frame = frame(DEVICE, &[]);
    let give_up = Instant::now() + Duration::from_secs(20);
    while laser.lock().beam.iter().filter(|b| b.lit).count() < 5000 {
        assert!(Instant::now() < give_up, "no light: {:?}", output.state());
        output.send(&frame).ok();
        std::thread::sleep(ms(10));
    }
    assert_eq!(output.info().model, "Test Cube");
    drop(output);
    while laser.lock().output {
        assert!(Instant::now() < give_up, "still on after closing");
        std::thread::sleep(ms(10));
    }
    stop.store(true, Ordering::SeqCst);
    there.join().unwrap();
}
