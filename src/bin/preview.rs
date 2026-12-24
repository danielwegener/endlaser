//! Dry-run preview renderer: runs the real show pipeline (audio → analysis →
//! effects → scanner → safety) without any laser and writes images.
//! Run `preview help` for the commands.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use endlaser::analysis::{Analyzer, AudioFeatures, DemoTrack};
use endlaser::decode::decode_mono;
use endlaser::effects::Look;
use endlaser::font::{FontInfo, VectorFont, system_fonts};
use endlaser::lyrics::{Sung, read_file};
use endlaser::lasers::{LaserSetup, MAX_LASERS, Mode, PICTURE_EDGE, Size};
use endlaser::render::{FILL, Raster};
use endlaser::safety::SafetyStatus;
use endlaser::show::{FRAME_RATE, ShowEngine};
use endlaser::splash::Splash;
use endlaser::svg::Artwork;

/// Seconds of audio the analysis hears before the preview starts, so tempo
/// and beat are already locked on in the first frame.
const WARMUP: f32 = 8.0;

const HELP: &str = "endlaser preview – Vorschau ohne Laser

  preview sheet [--out sheet.png|sheet.gif] [--seconds 5] [--fps 12] [--size 300]
                [--text \"ENDLASER\"] [--font <Name|Datei>] [--svg <Datei.svg|Ordner>]
                [--look bunt|matrix]
      alle Effekte nebeneinander, als Standbild (.png) oder animiert (.gif)

  preview anim  [--audio demo|song.mp3] [--start 30] [--seconds 10]
                [--effect auto|<Name>|<Nummer>] [--complexity 0..1] [--hue 0..1]
                [--text \"...\"] [--font <Name|Datei>]
                [--svg <Datei.svg|Ordner>] [--svg-fps 12] [--look bunt|matrix]
                [--fps 20] [--size 360] [--out show.gif] [--still letztes-bild.png]
                [--lasers 3|groß,klein,groß] [--mode gleich|gespiegelt|welle|abwechselnd|breitbild|aufgeteilt|auto]
                [--overlay on] [--fog on] [--test-picture on] [--lyrics <Datei.lrc>]
      die Show als GIF, so wie eine Kamera sie sähe; mit --lasers mehrere Laser nebeneinander,
      mit --overlay alle auf einer Fläche, mit --fog samt den Strahlen im Nebel

  preview splash [--out splash.gif] [--fps 20] [--size 480] [--font <Name|Datei>] [--still bild.png]
                 [--seconds 12]
      der Weihnachtsgruß vom Start der App

  preview text  [--text \"LASER\"] [--fonts \"Futura Bold,Impact,...\"] [--out fonts.png]
      ein Text in mehreren Schriften, mit Punktbedarf und Bildrate

  preview fonts [--filter helv]
      installierte Schriften auflisten

Zeilenumbruch im Text: \\n\nSVG: eine Datei, oder ein Ordner mit SVG-Dateien als Bildfolge (nach Namen sortiert).\nEffekt dazu: --effect grafik";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = args.split_first().map(|(c, r)| (c.as_str(), r)).unwrap_or(("help", &[]));
    let opts = Options::parse(rest)?;
    match cmd {
        "sheet" => sheet(&opts),
        "anim" => anim(&opts),
        "splash" => splash(&opts),
        "text" => font_sheet(&opts),
        "fonts" => {
            let filter = opts.filter.to_lowercase();
            for f in system_fonts().iter().filter(|f| f.name.to_lowercase().contains(&filter)) {
                println!("{}", f.name);
            }
            Ok(())
        }
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}

struct Options {
    out: Option<PathBuf>,
    audio: String,
    start: f32,
    seconds: Option<f32>,
    effect: String,
    complexity: Option<f32>,
    hue: Option<f32>,
    fps: Option<u32>,
    size: Option<usize>,
    text: String,
    font: Option<String>,
    fonts: Option<String>,
    filter: String,
    svg: Option<PathBuf>,
    svg_fps: f32,
    still: Option<PathBuf>,
    look: Look,
    lasers: Vec<Size>,
    /// None: the auto mode picks it.
    mode: Option<Mode>,
    test_picture: bool,
    overlay: bool,
    fog: bool,
    lyrics: Option<PathBuf>,
}

impl Options {
    fn parse(args: &[String]) -> anyhow::Result<Self> {
        let mut map = HashMap::new();
        let mut it = args.iter();
        while let Some(key) = it.next() {
            let name = key.strip_prefix("--").ok_or_else(|| anyhow!("unbekanntes Argument {key}"))?;
            let value = it.next().ok_or_else(|| anyhow!("--{name} braucht einen Wert"))?;
            map.insert(name.to_string(), value.clone());
        }
        let num = |k: &str| map.get(k).map(|v| v.parse::<f32>().with_context(|| format!("--{k}"))).transpose();
        let fps = num("fps")?.map(|f| f as u32);
        if fps.is_some_and(|f| f == 0 || !FRAME_RATE.is_multiple_of(f)) {
            bail!("--fps muss 60 teilen (10, 12, 15, 20, 30 oder 60)");
        }
        Ok(Self {
            out: map.get("out").map(PathBuf::from),
            audio: map.get("audio").cloned().unwrap_or_else(|| "demo".into()),
            start: num("start")?.unwrap_or(0.0),
            seconds: num("seconds")?,
            effect: map.get("effect").cloned().unwrap_or_else(|| "auto".into()),
            complexity: num("complexity")?,
            hue: num("hue")?,
            fps,
            size: num("size")?.map(|s| s as usize),
            text: map.get("text").cloned().unwrap_or_else(|| "ENDLASER".into()).replace("\\n", "\n"),
            font: map.get("font").cloned(),
            fonts: map.get("fonts").cloned(),
            filter: map.get("filter").cloned().unwrap_or_default(),
            svg: map.get("svg").map(PathBuf::from),
            still: map.get("still").map(PathBuf::from),
            svg_fps: num("svg-fps")?.unwrap_or(12.0),
            look: match map.get("look").map(String::as_str) {
                None | Some("bunt") => Look::Colorful,
                Some("matrix") => Look::Matrix,
                Some(other) => bail!("--look kennt bunt und matrix, nicht {other}"),
            },
            lasers: laser_sizes(map.get("lasers").map_or("1", String::as_str))?,
            mode: match map.get("mode").map(String::as_str) {
                None | Some("auto") => None,
                Some("gleich") => Some(Mode::Same),
                Some(name) => Some(Mode::find(name).ok_or_else(|| anyhow!("--mode kennt gleich, gespiegelt, welle, abwechselnd, breitbild, aufgeteilt und auto, nicht {name}"))?),
            },
            overlay: map.get("overlay").is_some_and(|v| v == "on"),
            lyrics: map.get("lyrics").map(PathBuf::from),
            fog: map.get("fog").is_some_and(|v| v == "on"),
            test_picture: map.get("test-picture").is_some_and(|v| v == "on"),
        })
    }
}

/// The lasers from left to right: a number, or the size of each one.
fn laser_sizes(spec: &str) -> anyhow::Result<Vec<Size>> {
    let sizes = match spec.parse::<usize>() {
        Ok(n) => vec![Size::Large; n],
        Err(_) => spec
            .split(',')
            .map(|s| match s.trim() {
                "groß" | "gross" => Ok(Size::Large),
                "klein" => Ok(Size::Small),
                other => bail!("--lasers braucht eine Zahl oder eine Liste aus groß und klein, nicht {other}"),
            })
            .collect::<Result<_, _>>()?,
    };
    if !(1..=MAX_LASERS).contains(&sizes.len()) {
        bail!("--lasers: 1 bis {MAX_LASERS} Laser");
    }
    Ok(sizes)
}

/// A font by name (or part of it), or a font file. None picks the default.
fn pick_font(fonts: &[FontInfo], spec: Option<&str>) -> anyhow::Result<Option<VectorFont>> {
    match spec {
        None => Ok(VectorFont::default_font(fonts)),
        Some(s) if Path::new(s).is_file() => Ok(Some(VectorFont::from_path(Path::new(s))?)),
        Some(s) => VectorFont::find(fonts, s)
            .map(Some)
            .ok_or_else(|| anyhow!("Schrift {s} nicht gefunden. Liste: preview fonts --filter <Teil des Namens>")),
    }
}

/// The artwork named by --svg, if any.
fn load_art(opts: &Options) -> anyhow::Result<Option<Artwork>> {
    let Some(path) = &opts.svg else { return Ok(None) };
    let art = Artwork::load(path, opts.svg_fps)?;
    let points: usize = art.frames.iter().flatten().map(|s| s.points.len()).sum();
    println!("Grafik: {} ({} Bild(er), {:.1} Bilder/s, {} Punkte)", art.name, art.frames.len(), art.fps, points);
    for warning in &art.warnings {
        println!("Hinweis: {warning}");
    }
    Ok(Some(art))
}

/// Where the preview's sound comes from.
enum Sound {
    Demo(DemoTrack),
    File { samples: Vec<f32>, pos: usize },
}

struct Listener {
    sound: Sound,
    sample_rate: u32,
    analyzer: Analyzer,
}

impl Listener {
    fn open(spec: &str, start: f32) -> anyhow::Result<Self> {
        let (sound, sample_rate, warm) = if spec == "demo" {
            (Sound::Demo(DemoTrack::new(44_100, 124.0)), 44_100, WARMUP)
        } else {
            let decoded = decode_mono(&PathBuf::from(spec))?;
            let secs = decoded.samples.len() as f32 / decoded.sample_rate as f32;
            println!("Song: {spec} ({secs:.0} s, {} Hz)", decoded.sample_rate);
            let from = ((start - WARMUP).max(0.0) * decoded.sample_rate as f32) as usize;
            (Sound::File { samples: decoded.samples, pos: from }, decoded.sample_rate, start.min(WARMUP))
        };
        let mut me = Self { sound, sample_rate, analyzer: Analyzer::new(sample_rate) };
        // Warm up the analysis on the audio before the preview starts.
        me.listen((warm * sample_rate as f32) as usize);
        Ok(me)
    }

    /// Feeds the next `n` samples to the analysis. False once the song ends.
    fn listen(&mut self, n: usize) -> bool {
        let mut buf = vec![0.0; n];
        let more = match &mut self.sound {
            Sound::Demo(t) => {
                t.fill(&mut buf);
                true
            }
            Sound::File { samples, pos } => {
                let end = (*pos + n).min(samples.len());
                buf.truncate(end - *pos);
                buf.copy_from_slice(&samples[*pos..end]);
                *pos = end;
                end < samples.len()
            }
        };
        self.analyzer.push(&buf);
        more
    }

    fn tick(&mut self) -> (bool, AudioFeatures) {
        let more = self.listen(self.sample_rate as usize / FRAME_RATE as usize);
        (more, self.analyzer.features())
    }
}

fn pick_effect(show: &mut ShowEngine, spec: &str) -> anyhow::Result<()> {
    if spec == "auto" {
        show.auto_mode = true;
        return Ok(());
    }
    let idx = match spec.parse::<usize>() {
        Ok(n) if (1..=show.effects.len()).contains(&n) => n - 1,
        _ => show
            .effects
            .iter()
            .position(|e| e.name().to_lowercase().starts_with(&spec.to_lowercase()))
            .ok_or_else(|| {
                let names: Vec<_> = show.effects.iter().enumerate().map(|(i, e)| format!("{} {}", i + 1, e.name())).collect();
                anyhow!("Effekt {spec} unbekannt. Verfügbar: auto, {}", names.join(", "))
            })?,
    };
    show.select(idx);
    Ok(())
}

/// One cell of a sheet: its own show engine and a caption.
struct Tile {
    show: ShowEngine,
    label: String,
}

const LABEL: [f32; 3] = [0.5, 0.5, 0.5];

/// Renders tiles in a grid: a still that ends on a beat (.png), or an
/// animation (.gif). Returns nothing; prints what each tile needed.
fn render_tiles(tiles: &mut [Tile], cols: usize, w: usize, h: usize, opts: &Options, out: &Path, caption: Option<&VectorFont>) -> anyhow::Result<()> {
    let rows = tiles.len().div_ceil(cols);
    let mut raster = Raster::new(w * cols, h * rows);
    let mut listener = Listener::open("demo", 0.0)?;
    let animated = out.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    let captions = |raster: &mut Raster, tiles: &[Tile]| {
        if let Some(font) = caption {
            for (i, t) in tiles.iter().enumerate() {
                let shape = font.layout_line(&t.label);
                raster.label(&shape, ((i % cols) * w + 8) as f32, ((i / cols) * h + 20) as f32, 13.0, LABEL);
            }
        }
    };

    if animated {
        let fps = opts.fps.unwrap_or(12);
        let sub = (FRAME_RATE / fps) as usize;
        let frames = (opts.seconds.unwrap_or(5.0) * fps as f32) as usize;
        let mut enc = gif::Encoder::new(BufWriter::new(File::create(out)?), raster.width as u16, raster.height as u16, &[])?;
        enc.set_repeat(gif::Repeat::Infinite)?;
        for f in 0..frames {
            raster.clear();
            for k in 0..sub {
                let (_, audio) = listener.tick();
                let t = (f * sub + k) as f32 / FRAME_RATE as f32;
                for (i, tile) in tiles.iter_mut().enumerate() {
                    let frame = tile.show.frame(t, &audio);
                    raster.draw_frame(frame.points(), (i % cols) * w, (i / cols) * h, w, h, 1.0 / sub as f32);
                }
            }
            captions(&mut raster, tiles);
            let mut frame = gif::Frame::from_rgb_speed(raster.width as u16, raster.height as u16, &raster.to_rgb8(), 10);
            frame.delay = (100 / fps) as u16;
            enc.write_frame(&frame)?;
        }
    } else {
        // Run a moment of show and stop right on a beat.
        let mut last: Vec<Vec<endlaser::laser::Point>> = vec![Vec::new(); tiles.len()];
        for f in 0..FRAME_RATE * 2 {
            let (_, audio) = listener.tick();
            for (i, tile) in tiles.iter_mut().enumerate() {
                last[i] = tile.show.frame(f as f32 / FRAME_RATE as f32, &audio).points().to_vec();
            }
            if f > FRAME_RATE && audio.beat_phase < 0.05 {
                break;
            }
        }
        for (i, pts) in last.iter().enumerate() {
            raster.draw_frame(pts, (i % cols) * w, (i / cols) * h, w, h, 1.0);
        }
        captions(&mut raster, tiles);
        write_png(out, &raster)?;
    }
    for t in tiles.iter() {
        let note = if t.show.simplified() { "  (Formen vereinfacht)" } else { "" };
        println!("{:<28} {:>3.0} Hz{note}", t.label, t.show.refresh_hz());
    }
    println!("geschrieben: {}", out.display());
    Ok(())
}

fn sheet(opts: &Options) -> anyhow::Result<()> {
    let out = opts.out.clone().unwrap_or_else(|| "sheet.png".into());
    let fonts = system_fonts();
    let font = pick_font(&fonts, opts.font.as_deref())?;
    let caption = VectorFont::default_font(&fonts);
    let art = load_art(opts)?;
    let engine = || {
        let mut show = ShowEngine::default();
        show.look = opts.look;
        show.set_text(&opts.text, font.clone());
        if let Some(art) = &art {
            show.set_art(art.clone());
        }
        show
    };
    let mut tiles = Vec::new();
    for i in 0..engine().effects.len() {
        let mut show = engine();
        // Leave out effects with nothing to show (no text, no artwork).
        if show.is_ready(i) {
            show.select(i);
            tiles.push(Tile { label: show.effect_name().to_string(), show });
        }
    }
    // One more text tile, in wave mode.
    let mut wave = engine();
    if let Some(text) = wave.effect_index("Text").filter(|&i| wave.is_ready(i)) {
        wave.select(text);
        wave.params.0[3] = 0.9;
        tiles.push(Tile { label: "Text (Welle)".into(), show: wave });
    }

    let size = opts.size.unwrap_or(300);
    render_tiles(&mut tiles, 5, size, size, opts, &out, caption.as_ref())
}

fn font_sheet(opts: &Options) -> anyhow::Result<()> {
    let out = opts.out.clone().unwrap_or_else(|| "fonts.png".into());
    let fonts = system_fonts();
    let caption = VectorFont::default_font(&fonts);
    let wanted: Vec<String> = match &opts.fonts {
        Some(list) => list.split(',').map(|s| s.trim().to_string()).collect(),
        None => ["Helvetica Bold", "Futura Bold", "Impact", "Marker Felt Wide", "Chalkduster", "Zapfino", "Courier New Bold", "Times New Roman Bold", "Papyrus"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };
    let mut tiles = Vec::new();
    for name in &wanted {
        let Ok(Some(font)) = pick_font(&fonts, Some(name)) else {
            println!("übersprungen (nicht installiert): {name}");
            continue;
        };
        let mut show = ShowEngine::default();
        let label = font.info.name.clone();
        show.set_text(&opts.text, Some(font));
        show.select(show.effect_index("Text").expect("text effect exists"));
        show.params.0[3] = 0.0; // whole text
        show.params.0[0] = 1.0; // as large as it goes
        tiles.push(Tile { show, label });
    }
    if tiles.is_empty() {
        bail!("keine der Schriften gefunden");
    }
    let w = opts.size.unwrap_or(400);
    render_tiles(&mut tiles, 3, w, w / 2, opts, &out, caption.as_ref())
}

fn anim(opts: &Options) -> anyhow::Result<()> {
    let out = opts.out.clone().unwrap_or_else(|| "show.gif".into());
    let mut listener = Listener::open(&opts.audio, opts.start)?;
    let mut show = ShowEngine::default();
    show.look = opts.look;
    let fonts = system_fonts();
    show.set_text(&opts.text, pick_font(&fonts, opts.font.as_deref())?);
    if let Some(art) = load_art(opts)? {
        show.set_art(art);
    }
    if let Some(path) = &opts.lyrics {
        let lyrics = read_file(path).map_err(|e| anyhow!(e))?;
        println!("Songtext: {} Zeilen", lyrics.lines);
        show.text.song = Some(Sung { lyrics: lyrics.into(), at: Some(opts.start) });
    }
    pick_effect(&mut show, &opts.effect)?;
    if !show.auto_mode && !show.is_ready(show.effect_idx) {
        bail!("Der Effekt {} hat nichts zu zeigen. Für Grafik: --svg <Datei oder Ordner>", show.effect_name());
    }
    if let Some(c) = opts.complexity {
        show.params.0[3] = c.clamp(0.0, 1.0);
    }
    if let Some(h) = opts.hue {
        show.params.0[2] = h.clamp(0.0, 1.0);
    }

    let setups: Vec<_> = opts.lasers.iter().enumerate().map(|(i, &size)| LaserSetup::new(&format!("Laser {}", i + 1), size, i as f32)).collect();
    show.restore_lasers(&setups);
    show.calibrating = opts.test_picture;
    show.orchestra.overlay = opts.overlay;
    if let Some(mode) = opts.mode {
        show.orchestra.mode = mode;
        show.orchestra.auto = false;
    } else if opts.overlay {
        show.orchestra.mode = Mode::Share;
    }

    let size = opts.size.unwrap_or(360);
    // As close together as in the app: the test pictures' frames touch.
    let step = if opts.overlay { 0.0 } else { size as f32 * PICTURE_EDGE * FILL };
    let width = size + (step * (setups.len() - 1) as f32) as usize;
    // In fog the lasers stand below the picture, on one surface spread out.
    let height = if opts.fog { size + size / 3 } else { size };
    let stand = |i: usize| match (opts.overlay, setups.len()) {
        (true, n) if n > 1 => width as f32 * (0.1 + 0.8 * i as f32 / (n - 1) as f32),
        _ => i as f32 * step + size as f32 / 2.0,
    };
    let fps = opts.fps.unwrap_or(20);
    let sub = (FRAME_RATE / fps) as usize; // ticks per GIF frame
    let frames = (opts.seconds.unwrap_or(10.0) * fps as f32) as usize;

    let mut enc = gif::Encoder::new(BufWriter::new(File::create(&out)?), width as u16, height as u16, &[])?;
    enc.set_repeat(gif::Repeat::Infinite)?;
    let mut raster = Raster::new(width, height);
    let mut timeline: Vec<(f32, (&'static str, Mode))> = Vec::new();
    let mut blocked = 0;
    let mut slowest = FRAME_RATE as f32;
    let mut ended = false;
    let mut audio = AudioFeatures::default();

    for f in 0..frames {
        raster.clear();
        for k in 0..sub {
            let (more, features) = listener.tick();
            ended |= !more;
            audio = features;
            let t = (f * sub + k) as f32 / FRAME_RATE as f32;
            if let Some(song) = &mut show.text.song {
                song.at = Some(opts.start + t);
            }
            show.frame(t, &audio);
            if show.lasers().iter().any(|l| l.picture().report().status == SafetyStatus::StaticBeamBlocked) {
                blocked += 1;
            }
            slowest = slowest.min(show.refresh_hz());
            // Several ticks per image, like a camera's exposure.
            for (i, laser) in show.lasers().iter().enumerate() {
                let light = laser.setup.size.drawn_power() / sub as f32;
                let points = laser.picture().points();
                raster.draw_frame(points, (i as f32 * step) as usize, 0, size, size, light);
                if opts.fog {
                    let half = size as f32 / 2.0;
                    raster.draw_fog(points, (stand(i), height as f32 - 2.0), (i as f32 * step + half, half), half, light * 0.12);
                }
            }
            let now = (show.effect_name(), show.orchestra.mode);
            if timeline.last().map(|(_, n)| *n) != Some(now) {
                timeline.push((t, now));
            }
        }
        // Beat lamps in the corner: red on the bar's first beat.
        for i in 0..4u32 {
            let on = audio.bar_beat == i && audio.beat_phase < 0.5;
            let c = match (on, i) {
                (true, 0) => [1.0, 0.15, 0.15],
                (true, _) => [0.2, 0.9, 0.4],
                _ => [0.12, 0.12, 0.12],
            };
            raster.dot(12.0 + i as f32 * 14.0, height as f32 - 12.0, 4.0, c);
        }
        let mut frame = gif::Frame::from_rgb_speed(width as u16, height as u16, &raster.to_rgb8(), 10);
        frame.delay = (100 / fps) as u16;
        enc.write_frame(&frame)?;
        if ended {
            println!("Song zu Ende nach {:.1} s", (f + 1) as f32 / fps as f32);
            break;
        }
    }

    // The last image as a still, if asked for.
    if let Some(path) = &opts.still {
        write_png(path, &raster)?;
    }

    println!("Tempo: {:.1} BPM (Sicherheit {:.0} %)", audio.bpm, audio.tempo_confidence * 100.0);
    println!("Niedrigste Bildrate: {slowest:.0} Hz");
    println!("Effekte:");
    for (t, (name, mode)) in &timeline {
        let mode = if setups.len() > 1 { format!(" · {}", mode.name()) } else { String::new() };
        println!("  {:>6.1} s  {name}{mode}", opts.start + t);
    }
    if blocked > 0 {
        println!("Achtung: {blocked} Ticks wegen stehendem Strahl dunkel geschaltet");
    }
    println!("geschrieben: {}", out.display());
    Ok(())
}

/// The greeting from the app's start, as a GIF.
fn splash(opts: &Options) -> anyhow::Result<()> {
    let out = opts.out.clone().unwrap_or_else(|| "splash.gif".into());
    let mut splash = Splash::new(pick_font(&system_fonts(), opts.font.as_deref())?);
    let (size, fps) = (opts.size.unwrap_or(480), opts.fps.unwrap_or(20));
    let sub = FRAME_RATE / fps; // ticks per GIF frame
    let end = opts.seconds.unwrap_or(f32::MAX);
    let mut enc = gif::Encoder::new(BufWriter::new(File::create(&out)?), size as u16, size as u16, &[])?;
    enc.set_repeat(gif::Repeat::Infinite)?;
    let mut raster = Raster::new(size, size);
    let mut slowest = FRAME_RATE as f32;
    let mut tick = 0;
    while tick as f32 / (FRAME_RATE as f32) < end {
        let Some(frame) = splash.frame(tick as f32 / FRAME_RATE as f32) else { break };
        if tick % sub == 0 {
            raster.clear();
        }
        slowest = slowest.min(splash.refresh_hz());
        raster.draw_frame(frame.points(), 0, 0, size, size, 1.0 / sub as f32);
        tick += 1;
        if tick % sub == 0 {
            let mut image = gif::Frame::from_rgb_speed(size as u16, size as u16, &raster.to_rgb8(), 10);
            image.delay = (100 / fps) as u16;
            enc.write_frame(&image)?;
        }
    }
    if let Some(path) = &opts.still {
        write_png(path, &raster)?;
    }
    println!("Niedrigste Bildrate: {slowest:.0} Hz");
    println!("geschrieben: {}", out.display());
    Ok(())
}

fn write_png(path: &Path, raster: &Raster) -> anyhow::Result<()> {
    let mut enc = png::Encoder::new(BufWriter::new(File::create(path)?), raster.width as u32, raster.height as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&raster.to_rgb8())?;
    Ok(())
}
