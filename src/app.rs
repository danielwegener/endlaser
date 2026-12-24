//! The desktop app: controls on the left, the laser simulator in the middle.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke as UiStroke, Vec2};

use crate::analysis::AudioFeatures;
use crate::audio::{AudioEngine, Source, SourceInfo, list_sources};
use crate::effects::{Look, Params};
use crate::font::{FontInfo, VectorFont, system_fonts};
use crate::laser::POINTS_PER_SECOND;
use crate::lasers::{Calibration, LaserSetup, MAX_LASERS, Mode, PICTURE_EDGE, Size};
use crate::lasercube;
use crate::lyrics;
use crate::midi::{self, KnobLearn, MidiConnection, MidiEvent};
use crate::outputs::Outputs;
use crate::safety::{DeviceId, LaserId, SafeFrame, SafetyConfig, SafetyStage, SafetyStatus, Zone, zone_store_path};
use crate::settings::{Settings, StoredLaser};
use crate::show::{FRAME_RATE, Laser, ShowEngine};
use crate::songs::Songs;
use crate::splash::Splash;
use crate::svg::Artwork;
use crate::zone_dialog::ZoneDialog;

/// So much silence from the system sound and a note appears.
const SILENCE_NOTE: Duration = Duration::from_secs(4);
const NO_SOUND: &str = if cfg!(target_os = "macos") {
    "Es kommt kein Ton an. Spielt auf diesem Gerät gerade Musik? Wenn ja: Erlaube endlaser das Mithören unter Systemeinstellungen → Datenschutz & Sicherheit → „Aufnahme von Bildschirm & Systemaudio“ und starte es neu."
} else {
    "Es kommt kein Ton an. Spielt auf diesem Gerät gerade Musik?"
};

pub struct LaserApp {
    started: Instant,

    sources: Vec<SourceInfo>,
    source_idx: usize,
    engine: Option<AudioEngine>,
    audio_error: Option<String>,

    show: ShowEngine,
    fonts: Vec<FontInfo>,
    font_filter: String,
    text_input: String,
    font_error: Option<String>,
    svg_path: String,
    svg_status: Option<Result<String, String>>,

    midi_ports: Vec<String>,
    midi: Option<MidiConnection>,
    midi_error: Option<String>,
    knobs: KnobLearn,
    last_midi: Option<MidiEvent>,

    zone_dialog: ZoneDialog,
    outputs: Outputs,
    /// The lyrics of what Spotify plays.
    songs: Songs,
    /// When the show's next tick is due, in seconds since the start.
    next_tick: f64,
    show_blank: bool,
    show_fog: bool,
    /// The laser whose place and calibration the controls show.
    laser_idx: usize,

    settings: Settings,
    settings_path: Option<PathBuf>,
    /// Where the zones are stored, one file for each laser.
    zone_folder: Option<PathBuf>,
    /// The greeting, while it plays, and when it started.
    splash: Option<(Splash, Option<Instant>)>,
}

impl Default for LaserApp {
    fn default() -> Self {
        Self::new()
    }
}

/// The safety stage of a laser, with the zone stored for it.
fn stage_of(folder: Option<&std::path::Path>, laser: LaserId, device: Option<DeviceId>) -> SafetyStage {
    match folder {
        Some(folder) => SafetyStage::load(SafetyConfig::default(), laser, device, folder),
        None => SafetyStage::new(SafetyConfig::default()),
    }
}

impl LaserApp {
    pub fn new() -> Self {
        // The zones live outside the project folder, per computer.
        let zone_folder = zone_store_path();
        let settings_path = zone_folder.as_ref().map(|p| p.join("settings.txt"));
        let settings = settings_path.as_deref().map(Settings::load).unwrap_or_default();
        let stage = |l: &StoredLaser| stage_of(zone_folder.as_deref(), l.id.clone(), l.device);
        let mut show = ShowEngine::with_safety(FRAME_RATE, stage(&settings.lasers[0]));
        *show.laser_setup(0) = settings.lasers[0].setup.clone();
        for laser in &settings.lasers[1..] {
            show.add_laser_with(laser.setup.clone(), stage(laser));
        }
        let mut app = Self {
            started: Instant::now(),
            sources: list_sources(),
            source_idx: 0,
            engine: None,
            audio_error: None,
            show,
            fonts: Vec::new(),
            font_filter: String::new(),
            text_input: "ENDLASER".into(),
            font_error: None,
            svg_path: String::new(),
            svg_status: None,
            midi_ports: midi::list_ports(),
            midi: None,
            midi_error: None,
            knobs: KnobLearn::default(),
            last_midi: None,
            zone_dialog: ZoneDialog::default(),
            outputs: Outputs::default(),
            songs: Songs::new(settings.songs.clone()),
            next_tick: 0.0,
            show_blank: false,
            show_fog: false,
            laser_idx: 0,
            settings,
            settings_path,
            zone_folder,
            splash: None,
        };
        app.fonts = system_fonts();
        let font = VectorFont::default_font(&app.fonts);
        if app.settings.splash {
            app.splash = Some((Splash::new(font.clone()), None));
        }
        app.show.set_text(&app.text_input, font);
        app.show.orchestra = app.settings.orchestra;
        // A laser that has just been given an id keeps it from now on.
        if app.settings.lasers.len() > 1
            && let Some(path) = &app.settings_path
        {
            app.settings.save(path).ok();
        }
        app.start_source(0);
        app
    }

    fn start_source(&mut self, idx: usize) {
        self.engine = None; // stop the old one first
        self.source_idx = idx;
        match AudioEngine::start(&self.sources[idx].source) {
            Ok(e) => {
                self.engine = Some(e);
                self.audio_error = None;
            }
            Err(e) => self.audio_error = Some(format!("{e:#}")),
        }
    }

    /// Loads an .svg file or a folder of them and shows it right away.
    fn load_svg(&mut self, path: &std::path::Path) {
        self.svg_path = path.display().to_string();
        match Artwork::load(path, 12.0) {
            Ok(art) => {
                let mut status = format!("{}: {} Bild(er)", art.name, art.frames.len());
                for warning in &art.warnings {
                    status.push_str(&format!("\nHinweis: {warning}"));
                }
                self.svg_status = Some(Ok(status));
                self.show.set_art(art);
                if let Some(i) = self.show.effect_index("Grafik") {
                    self.show.select(i);
                }
            }
            Err(e) => self.svg_status = Some(Err(format!("{e:#}"))),
        }
    }

    /// Files dragged onto the window: SVG artwork, SVG folders, lyrics or
    /// folders of them, or fonts.
    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for path in dropped.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()) {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if lyrics::is_lyrics_file(&path) {
                self.songs.drop_file(&path);
            } else if path.is_dir() && lyrics::holds_lyrics(&path) {
                self.songs.use_folder(&path.display().to_string());
            } else if path.is_dir() || ext == "svg" {
                self.load_svg(&path);
            } else if matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc") {
                match VectorFont::from_path(&path) {
                    Ok(font) => {
                        self.show.set_text(&self.text_input, Some(font));
                        self.font_error = None;
                        if let Some(i) = self.show.effect_index("Text") {
                            self.show.select(i);
                        }
                    }
                    Err(e) => self.font_error = Some(format!("{e:#}")),
                }
            }
        }
    }

    fn handle_midi(&mut self) {
        let Some(conn) = &self.midi else { return };
        let events: Vec<MidiEvent> = conn.events.try_iter().collect();
        for ev in events {
            self.last_midi = Some(ev);
            match ev {
                MidiEvent::ControlChange { channel, cc, value } => {
                    if let Some(slot) = self.knobs.slot(channel, cc, self.show.params.0.len()) {
                        self.show.params.0[slot] = value as f32 / 127.0;
                    }
                }
                // Any pad or key picks an effect and leaves auto mode.
                MidiEvent::NoteOn { note, .. } => self.show.select(note as usize),
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, audio: &AudioFeatures) {
        ui.heading("endlaser");
        ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).weak());
        ui.add_space(8.0);

        // --- Safety first: always at the top.
        let blackout = self.show.safety().config.blackout;
        let label = if blackout { "⏵ Blackout aufheben (Leertaste)" } else { "⏹ BLACKOUT (Leertaste)" };
        let color = if blackout { Color32::from_rgb(40, 120, 40) } else { Color32::from_rgb(170, 30, 30) };
        if ui.add_sized([ui.available_width(), 36.0], egui::Button::new(RichText::new(label).strong()).fill(color)).clicked() {
            self.show.safety_config().blackout = !blackout;
        }
        {
            // All lasers together; the most serious state is the one to show.
            let reports = || self.show.lasers().iter().filter(|l| l.setup.on).map(|l| l.picture().report());
            let any = |status| reports().any(|r| r.status == status);
            let lit: usize = reports().map(|r| r.lit_points).sum();
            let broken: Vec<String> = self.show.broken_zones().map(|i| format!("{} „{}“", i + 1, self.show.lasers()[i].setup.name)).collect();
            let (text, color) = if !broken.is_empty() {
                ("Zone ungültig: alles dunkel".to_string(), Color32::from_rgb(255, 80, 80))
            } else if blackout {
                ("Blackout aktiv".to_string(), Color32::YELLOW)
            } else if any(SafetyStatus::StaticBeamBlocked) {
                ("Stehender Strahl blockiert!".to_string(), Color32::from_rgb(255, 80, 80))
            } else {
                (format!("Sicherheit OK · {lit} Punkte an"), Color32::from_rgb(90, 200, 90))
            };
            ui.colored_label(color, text);
            if !broken.is_empty() && self.show.lasers().len() > 1 {
                ui.small(format!("Betroffen: Laser {}. Setze die Zone unter „Sicherheit“ neu.", broken.join(", ")));
            }
            let blanked: usize = reports().map(|r| r.zone_blanked).sum();
            if blanked > 0 {
                ui.small(format!("Zone hat {blanked} Punkte abgeschaltet"));
            }
        }
        self.outputs.switch(ui, &mut self.show);
        ui.separator();

        // --- Audio.
        ui.label(RichText::new("Audioquelle").strong());
        let mut chosen = None;
        egui::ComboBox::from_id_salt("source")
            .width(ui.available_width())
            .selected_text(self.sources[self.source_idx].label.clone())
            .show_ui(ui, |ui| {
                for (i, s) in self.sources.iter().enumerate() {
                    if ui.selectable_label(i == self.source_idx, s.label.clone()).clicked() {
                        chosen = Some(i);
                    }
                }
            });
        if let Some(i) = chosen {
            self.start_source(i);
        }
        if let Some(e) = &self.audio_error {
            ui.colored_label(Color32::from_rgb(255, 120, 80), e);
        }
        let system = matches!(self.sources[self.source_idx].source, Source::System { .. });
        if system && self.engine.as_ref().is_some_and(|e| e.silent_for() > SILENCE_NOTE) {
            ui.colored_label(Color32::YELLOW, NO_SOUND);
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{:.0} BPM", audio.bpm)).size(22.0).strong());
            for i in 0..4 {
                let on = audio.bar_beat == i && audio.beat_phase < 0.5;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                let c = match (on, i) {
                    (true, 0) => Color32::from_rgb(255, 60, 60),
                    (true, _) => Color32::from_rgb(60, 220, 120),
                    _ => Color32::from_gray(50),
                };
                ui.painter().circle_filled(rect.center(), 6.0, c);
            }
        });
        ui.small(format!("Tempo-Sicherheit {:.0} %", audio.tempo_confidence * 100.0));
        for (name, v) in [("Bass", audio.bass), ("Mitten", audio.mid), ("Höhen", audio.high)] {
            ui.add(egui::ProgressBar::new(v).text(name).desired_width(ui.available_width()));
        }
        ui.separator();

        // --- Effects.
        ui.horizontal(|ui| {
            ui.label(RichText::new("Effekt").strong());
            ui.toggle_value(&mut self.show.auto_mode, "Auto-Regie");
            let mut matrix = self.show.look == Look::Matrix;
            if ui.toggle_value(&mut matrix, "Matrix-Look").on_hover_text("Alle Effekte in Grün").changed() {
                self.show.look = if matrix { Look::Matrix } else { Look::Colorful };
            }
        });
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            for (i, e) in self.show.effects.iter().enumerate() {
                if ui.selectable_label(i == self.show.effect_idx, e.name()).clicked() {
                    pick = Some(i);
                }
            }
        });
        if let Some(i) = pick {
            self.show.select(i);
        }
        ui.add_space(4.0);
        for (i, name) in Params::NAMES.iter().enumerate() {
            let knob = self.knobs.bound.get(i).map(|(ch, cc)| format!("  [CC{cc}/{}]", ch + 1)).unwrap_or_default();
            ui.add(egui::Slider::new(&mut self.show.params.0[i], 0.0..=1.0).text(format!("{name}{knob}")));
        }
        ui.separator();

        self.laser_controls(ui);
        ui.separator();

        // --- Text.
        ui.label(RichText::new("Text").strong());
        if ui.add(egui::TextEdit::multiline(&mut self.text_input).desired_rows(2).desired_width(f32::INFINITY)).changed() {
            let font = self.show.text.font.clone();
            self.show.set_text(&self.text_input, font);
        }
        let current_font = self.show.text.font.as_ref().map(|f| f.info.name.clone()).unwrap_or_else(|| "– keine Schrift –".into());
        ui.add(egui::TextEdit::singleline(&mut self.font_filter).hint_text("Schrift suchen …").desired_width(f32::INFINITY));
        let filter = self.font_filter.to_lowercase();
        let mut font_pick = None;
        egui::ComboBox::from_id_salt("font").width(ui.available_width()).selected_text(current_font).show_ui(ui, |ui| {
            for f in self.fonts.iter().filter(|f| filter.is_empty() || f.name.to_lowercase().contains(&filter)).take(300) {
                if ui.selectable_label(false, f.name.clone()).clicked() {
                    font_pick = Some(f.clone());
                }
            }
        });
        if let Some(info) = font_pick {
            match VectorFont::load(&info) {
                Ok(font) => {
                    self.show.set_text(&self.text_input, Some(font));
                    self.font_error = None;
                }
                Err(e) => self.font_error = Some(format!("{e:#}")),
            }
        }
        if let Some(e) = &self.font_error {
            ui.colored_label(Color32::from_rgb(255, 120, 80), e);
        }
        ui.small("Effekt „Text“ wählen. Komplexität: ganzer Text · Wort pro Schlag · Welle. Viel Text flimmert auf einem echten Laser.");
        ui.separator();

        self.songs.controls(ui, &mut self.show);
        ui.separator();

        // --- Artwork.
        ui.label(RichText::new("Grafik (SVG)").strong());
        ui.horizontal(|ui| {
            let load = ui.button("Laden").clicked();
            ui.add(egui::TextEdit::singleline(&mut self.svg_path).hint_text("Pfad zu .svg oder Ordner").desired_width(f32::INFINITY));
            if load && !self.svg_path.trim().is_empty() {
                let path = std::path::PathBuf::from(self.svg_path.trim());
                self.load_svg(&path);
            }
        });
        match &self.svg_status {
            Some(Ok(msg)) => {
                ui.small(msg);
            }
            Some(Err(e)) => {
                ui.colored_label(Color32::from_rgb(255, 120, 80), e);
            }
            None => {}
        }
        ui.small("Oder eine SVG-Datei, einen Ordner mit SVGs (Bildfolge) oder eine Schriftdatei ins Fenster ziehen. Animationen im SVG (SMIL) werden beim Laden in eine Bildfolge gebacken; Skripte werden nie ausgeführt.");
        ui.separator();

        // --- MIDI.
        ui.label(RichText::new("MIDI").strong());
        let current = self.midi.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| "– kein Gerät –".into());
        let mut connect_to = None;
        let mut disconnect = false;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("midi").width(ui.available_width() - 30.0).selected_text(current).show_ui(ui, |ui| {
                if ui.selectable_label(self.midi.is_none(), "– kein Gerät –").clicked() {
                    disconnect = true;
                }
                for p in &self.midi_ports {
                    if ui.selectable_label(false, p.clone()).clicked() {
                        connect_to = Some(p.clone());
                    }
                }
            });
            if ui.button("⟳").on_hover_text("MIDI-Geräte neu suchen").clicked() {
                self.midi_ports = midi::list_ports();
            }
        });
        if disconnect {
            self.midi = None;
        }
        if let Some(p) = connect_to {
            match midi::connect(&p) {
                Ok(c) => {
                    self.midi = Some(c);
                    self.midi_error = None;
                }
                Err(e) => self.midi_error = Some(format!("{e:#}")),
            }
        }
        if let Some(e) = &self.midi_error {
            ui.colored_label(Color32::from_rgb(255, 120, 80), e);
        }
        ui.small("Regler: der erste gedrehte steuert „Größe“, der nächste „Tempo“ usw. Pads/Tasten wählen einen Effekt.");
        if ui.small_button("Regler-Zuordnung zurücksetzen").clicked() {
            self.knobs = KnobLearn::default();
        }
        if let Some(ev) = self.last_midi {
            ui.small(format!("Zuletzt: {ev:?}"));
        }
        ui.separator();

        // --- Safety settings.
        ui.label(RichText::new("Sicherheit (App-Seite)").strong());
        if self.show.lasers().len() > 1 {
            ui.small("Jeder Laser hat seine eigene Zone. Welcher dran ist, wählst du oben unter „Laser“.");
        }
        self.zone_dialog.show(ui, &mut self.show, self.laser_idx);
        ui.add(egui::Slider::new(&mut self.show.safety_config().max_brightness, 0.0..=1.0).text("Max. Helligkeit"));
        ui.checkbox(&mut self.show_blank, "Dunkelfahrten zeigen");
        ui.checkbox(&mut self.show_fog, "Strahlen im Nebel zeigen").on_hover_text("Nur im Simulator: die Strahlen vom Laser bis zum Bild");
        ui.separator();

        // --- The greeting.
        ui.label(RichText::new("Startbildschirm").strong());
        self.splash_switch(ui);
        if ui.button("Jetzt ansehen").clicked() {
            self.splash = Some((Splash::new(VectorFont::default_font(&self.fonts)), None));
        }
    }

    /// The lasers: how they play together, where they stand, calibration.
    fn laser_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Laser").strong());
        self.laser_idx = self.laser_idx.min(self.show.lasers().len() - 1);
        ui.horizontal_wrapped(|ui| {
            for (i, laser) in self.show.lasers().iter().enumerate() {
                let mut name = RichText::new(format!("{} {}", i + 1, laser.setup.name));
                if !laser.setup.on {
                    name = name.weak().strikethrough();
                }
                if ui.selectable_label(i == self.laser_idx, name).clicked() {
                    self.laser_idx = i;
                }
            }
        });
        let count = self.show.lasers().len();
        let mut add = None;
        ui.add_enabled_ui(count < MAX_LASERS, |ui| {
            ui.horizontal(|ui| {
                add = ui.button("+ Großer Laser").clicked().then_some(Size::Large);
                add = add.or(ui.button("+ Kleiner Laser").clicked().then_some(Size::Small));
            });
        });
        if let Some(size) = add {
            // It joins on the right, at the first free place.
            let right = self.show.lasers().iter().map(|l| l.setup.place).fold(f32::MIN, f32::max);
            let setup = LaserSetup::new(&format!("Laser {}", count + 1), size, (right + 1.0).min(LaserSetup::FARTHEST));
            // A new laser has a new id, so it starts without an approved zone.
            self.show.add_laser_with(setup, stage_of(self.zone_folder.as_deref(), LaserId::fresh(), None));
            self.laser_idx = count;
        }

        if count > 1 {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Zusammenspiel");
                ui.toggle_value(&mut self.show.orchestra.auto, "wechselt mit").on_hover_text("Die Auto-Regie wechselt auch das Zusammenspiel");
            });
            let orchestra = &mut self.show.orchestra;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut orchestra.overlay, false, "Bilder nebeneinander");
                if ui.selectable_value(&mut orchestra.overlay, true, "auf einer Fläche").clicked() && orchestra.mode == Mode::Same {
                    // The same lines three times over would only add up.
                    orchestra.mode = Mode::Share;
                }
            });
            ui.horizontal_wrapped(|ui| {
                for mode in Mode::ALL {
                    if ui.selectable_label(orchestra.mode == mode, mode.name()).clicked() {
                        orchestra.mode = mode;
                        orchestra.auto = false;
                    }
                }
            });
            match orchestra.mode {
                Mode::Same if orchestra.overlay => ui.small("Alle zeichnen dieselben Linien auf dieselbe Stelle: Ihr Licht addiert sich."),
                Mode::Same => ui.small("Alle Laser zeigen dasselbe Bild."),
                Mode::Share => ui.small("Jeder Laser zeichnet einen anderen Teil der Linien. Auf einer Fläche ergibt das ein Bild, mit Strahlen aus mehreren Richtungen."),
                Mode::Wide if orchestra.overlay => ui.small("Jeder Laser zeichnet einen Streifen des gemeinsamen Bildes."),
                Mode::Mirror => ui.small("Die rechte Hälfte zeigt das Bild spiegelverkehrt."),
                Mode::Wave => ui.add(egui::Slider::new(&mut orchestra.wave_beats, 0.0..=1.0).text("Schläge Abstand")),
                Mode::Turns => ui.small("Mit jedem Schlag ist der nächste Laser dran, von links nach rechts."),
                Mode::Wide => ui
                    .add(egui::Slider::new(&mut orchestra.wide_height, 0.0..=1.0).text("Höhe"))
                    .on_hover_text("0: in die Breite gezogen · 1: gleichmäßig vergrößert, oben und unten abgeschnitten"),
            };
        }

        ui.add_space(4.0);
        let idx = self.laser_idx;
        let mut remove = false;
        ui.group(|ui| {
            let refresh = self.show.lasers()[idx].refresh_hz();
            let safety = self.show.lasers()[idx].safety();
            let zone = match (safety.zone_approved(), safety.device()) {
                (true, Some(device)) => format!("Zone bestätigt für Gerät {device}"),
                (true, None) => "Zone bestätigt, aber kein Gerät: nur Simulator".into(),
                (false, None) => "Zone nicht bestätigt: nur Simulator".into(),
                (false, Some(_)) => "Zone nicht bestätigt: Der Laser bleibt dunkel".into(),
            };
            let setup = self.show.laser_setup(idx);
            ui.horizontal(|ui| {
                ui.checkbox(&mut setup.on, "an");
                ui.add(egui::TextEdit::singleline(&mut setup.name).char_limit(24).desired_width(120.0));
                ui.selectable_value(&mut setup.size, Size::Large, "groß");
                ui.selectable_value(&mut setup.size, Size::Small, "klein");
            });
            ui.small(format!("{refresh:.0} Hz · {zone}"));
            self.outputs.device_controls(ui, &mut self.show, idx);
            let setup = self.show.laser_setup(idx);
            if count > 1 {
                let far = LaserSetup::FARTHEST;
                ui.add(egui::Slider::new(&mut setup.place, -far..=far).step_by(0.05).text("Standort"))
                    .on_hover_text("Links (−) bis rechts (+), gezählt in Bildbreiten. Nebeneinander bei Abstand 1 berühren sich die Bilder.");
            }
            if idx > 0 {
                remove = ui.small_button("Laser entfernen").clicked();
            }
        });
        if remove {
            self.show.remove_laser(idx);
            self.laser_idx = idx - 1;
            return;
        }

        ui.toggle_value(&mut self.show.calibrating, "Kalibrieren (Testbild)");
        if self.show.calibrating {
            let overlay = count > 1 && self.show.orchestra.overlay;
            let c = &mut self.show.laser_setup(idx).calibration;
            ui.group(|ui| {
                let goal = if overlay { "bis alle Rahmen und Kreuze genau aufeinanderliegen" } else { "bis sich die Rahmen der Nachbarn berühren und auf einer Höhe stehen" };
                ui.small(format!("Jeder Laser zeigt Rahmen, Kreuz und seine Nummer. Stelle ein, {goal}. Fehlt ein Stück vom Rahmen, liegt es außerhalb der Zone: Die Zone bewegt sich nicht mit."));
                ui.add(egui::Slider::new(&mut c.shift_x, -1.0..=1.0).text("links/rechts"));
                ui.add(egui::Slider::new(&mut c.shift_y, -1.0..=1.0).text("runter/hoch"));
                ui.add(egui::Slider::new(&mut c.size, 0.2..=1.5).text("Bildgröße"));
                ui.add(egui::Slider::new(&mut c.width, 0.5..=1.5).text("Breite"));
                ui.add(egui::Slider::new(&mut c.turn, -180.0..=180.0).text("Drehwinkel °"));
                ui.add(egui::Slider::new(&mut c.lean_x, -0.4..=0.4).text("Trapez links/rechts")).on_hover_text("Wenn der Rahmen auf einer Seite höher ist, weil der Laser seitlich steht");
                ui.add(egui::Slider::new(&mut c.lean_y, -0.4..=0.4).text("Trapez unten/oben")).on_hover_text("Wenn der Rahmen oben oder unten breiter ist");
                ui.add(egui::Slider::new(&mut c.brightness, 0.0..=1.0).text("Helligkeit"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut c.mirror, "spiegelverkehrt");
                    if ui.button("Zurücksetzen").clicked() {
                        *c = Calibration::default();
                    }
                });
            });
        }
    }

    /// Runs the show at its own pace, however often the screen is drawn: the
    /// real lasers get exactly as many points as they play.
    fn run_show(&mut self, audio: &AudioFeatures) {
        let now = self.started.elapsed().as_secs_f64();
        if now - self.next_tick > 0.05 {
            self.next_tick = now; // after a pause: go on, do not catch up
        }
        while self.next_tick <= now {
            self.show.frame(self.next_tick as f32, audio);
            self.outputs.tick(&self.show);
            self.next_tick += 1.0 / FRAME_RATE as f64;
        }
    }

    /// Saves the lasers and the lyrics' settings whenever something about them
    /// has changed and the mouse button is up, so not on every step of a slider.
    fn remember(&mut self, ctx: &egui::Context) {
        let stored = |l: &Laser| StoredLaser { id: l.safety().laser().clone(), device: l.safety().device(), setup: l.setup.clone() };
        let now: Vec<StoredLaser> = self.show.lasers().iter().map(stored).collect();
        let same = self.settings.orchestra == self.show.orchestra && self.settings.lasers == now && self.settings.songs == self.songs.settings;
        if same || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        self.settings.orchestra = self.show.orchestra;
        self.settings.lasers = now;
        self.settings.songs = self.songs.settings.clone();
        if let Some(path) = &self.settings_path {
            // If it cannot be saved, the lasers are as before next time.
            self.settings.save(path).ok();
        }
    }

    fn splash_switch(&mut self, ui: &mut egui::Ui) {
        if ui.checkbox(&mut self.settings.splash, "Weihnachtsgruß beim Start zeigen").changed()
            && let Some(path) = &self.settings_path
        {
            // If it cannot be saved, the greeting just comes again.
            self.settings.save(path).ok();
        }
    }

    /// Plays the greeting over the whole window. Any key, a click on the
    /// picture or the button ends it early.
    fn greeting(&mut self, ui: &mut egui::Ui) {
        let Some((splash, started)) = &mut self.splash else { return };
        // The clock starts with the first picture, not while the app loads.
        let time = started.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
        let frame = splash.frame(time);
        let mut done = frame.is_none() || ui.ctx().input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })));

        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::from_rgb(4, 4, 8))).show(ui, |ui| {
            let full = ui.available_rect_before_wrap();
            let bar = Rect::from_min_max(Pos2::new(full.left() + 16.0, full.bottom() - 40.0), full.max - Vec2::splat(12.0));
            let picture = Rect::from_min_max(full.min, Pos2::new(full.right(), bar.top()));
            done |= ui.allocate_rect(picture, egui::Sense::click()).clicked();
            let side = picture.width().min(picture.height()) * 1.05;
            if let Some(frame) = &frame {
                let to_screen = |x: f32, y: f32| picture.center() + Vec2::new(x, -y) * side * 0.5;
                draw_beam(&ui.painter_at(picture), frame, to_screen, false, 1.0);
            }
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
                ui.horizontal(|ui| {
                    self.splash_switch(ui);
                    done |= ui.button("Überspringen").clicked();
                });
            });
        });
        if done {
            self.splash = None;
        }
    }

    /// All lasers side by side, each where it stands.
    fn simulator(&mut self, ui: &mut egui::Ui, audio: &AudioFeatures) {
        let full = ui.available_rect_before_wrap();
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, Color32::from_rgb(4, 4, 8));
        let lasers = self.show.lasers();
        let several = lasers.len() > 1;
        let overlay = several && self.show.orchestra.overlay;
        let places = || lasers.iter().map(|l| l.setup.place);
        let (left, right) = (places().fold(f32::MAX, f32::min), places().fold(f32::MIN, f32::max));
        // One picture width is what the test picture's frame spans, so the
        // frames of neighbours touch and a wide picture joins up.
        let across = if overlay { 1.0 } else { (right - left) * PICTURE_EDGE + 1.0 };
        // In fog the lasers stand below the picture.
        let below = if self.show_fog || several { 60.0 } else { 0.0 };
        let side = ((full.width() - 24.0) / across).min(full.height() - 24.0 - 2.0 * below);
        let from_middle = move |place: f32| place - (left + right) / 2.0;
        let area_of = move |place: f32| {
            let x = if overlay { 0.0 } else { from_middle(place) * side * PICTURE_EDGE };
            Rect::from_center_size(full.center() + Vec2::new(x, 0.0), Vec2::splat(side))
        };
        // Where a laser stands: below its picture, or spread out below the
        // one they share.
        let stand_of = |place: f32| {
            let x = if overlay { from_middle(place) / (right - left).max(1.0) * (full.width() - 160.0) } else { from_middle(place) * side * PICTURE_EDGE };
            Pos2::new(full.center().x + x, full.bottom() - 44.0)
        };

        for (i, laser) in lasers.iter().enumerate() {
            let area = area_of(laser.setup.place);
            let to_screen = |x: f32, y: f32| Pos2::new(area.center().x + x * side * 0.5, area.center().y - y * side * 0.5);
            // Projection area and safety zone outlines.
            if !several {
                painter.rect_stroke(area, 0.0, UiStroke::new(1.0, Color32::from_gray(30)), egui::StrokeKind::Inside);
            }
            let outline = |z: Zone, width: f32, color: Color32| {
                let zr = Rect::from_two_pos(to_screen(z.x0, z.y0), to_screen(z.x1, z.y1));
                painter.rect_stroke(zr, 0.0, UiStroke::new(width, color), egui::StrokeKind::Inside);
            };
            outline(laser.safety().zone(), 1.0, Color32::from_rgb(90, 30, 30));
            for &area in laser.safety().dead() {
                let area_on_screen = Rect::from_two_pos(to_screen(area.x0, area.y0), to_screen(area.x1, area.y1));
                painter.rect_filled(area_on_screen, 0.0, Color32::from_rgba_unmultiplied(120, 20, 20, 60));
                outline(area, 1.0, Color32::from_rgb(90, 30, 30));
            }
            // The dialog changes the zone of this one laser and no other.
            if let Some(draft) = self.zone_dialog.proposed()
                && draft.laser == *laser.safety().laser()
            {
                outline(draft.zone, 1.5, Color32::YELLOW);
                for &area in &draft.dead {
                    outline(area, 1.5, Color32::from_rgb(255, 120, 0));
                }
            }
            if several {
                let size = if laser.setup.size == Size::Small { " (klein)" } else { "" };
                let off = if laser.setup.on { "" } else { " · aus" };
                let gray = Color32::from_gray(if i == self.laser_idx { 210 } else { 110 });
                let at = if overlay || self.show_fog { stand_of(laser.setup.place) + Vec2::new(0.0, 4.0) } else { Pos2::new(area.center().x, area.bottom() + 6.0) };
                painter.text(at, egui::Align2::CENTER_TOP, format!("{} {}{size}{off}", i + 1, laser.setup.name), egui::FontId::proportional(13.0), gray);
            }
        }
        // The light on top of all outlines, because pictures may overlap.
        for laser in lasers {
            let area = area_of(laser.setup.place);
            let to_screen = |x: f32, y: f32| Pos2::new(area.center().x + x * side * 0.5, area.center().y - y * side * 0.5);
            let power = laser.setup.size.drawn_power();
            if self.show_fog {
                draw_fog(&painter, laser.picture(), stand_of(laser.setup.place), to_screen, power);
            }
            draw_beam(&painter, laser.picture(), to_screen, self.show_blank, power);
        }

        let effect = self.show.effects[self.show.effect_idx].name();
        let mode = if self.show.auto_mode { "Auto" } else { "Manuell" };
        painter.text(
            full.left_top() + Vec2::new(12.0, 10.0),
            egui::Align2::LEFT_TOP,
            format!("{effect} · {mode} · Takt {} · {:.0} BPM", self.show.bars, audio.bpm),
            egui::FontId::monospace(13.0),
            Color32::from_gray(140),
        );
        let load = if self.show.zone_draft.is_some() {
            "Zone wird eingestellt".to_string()
        } else if self.show.calibrating {
            format!("{} Laser · Testbild", lasers.len())
        } else if several {
            format!("{} Laser · {}", lasers.len(), self.show.orchestra.mode.name())
        } else {
            format!("{} Punkte/Bild", lasers[0].picture().points().len())
        };
        painter.text(
            full.left_bottom() + Vec2::new(12.0, -10.0),
            egui::Align2::LEFT_BOTTOM,
            format!("{load} · {:.0} Hz · {POINTS_PER_SECOND} pps · {}", self.show.refresh_hz(), self.outputs.summary()),
            egui::FontId::monospace(11.0),
            Color32::from_gray(90),
        );

        // A click on a laser's picture picks it for the controls.
        let click = ui.allocate_rect(full, egui::Sense::click());
        if let Some(pos) = click.interact_pointer_pos().filter(|_| click.clicked())
            && !overlay
            && let Some(i) = self.show.lasers().iter().position(|l| area_of(l.setup.place).contains(pos))
        {
            self.laser_idx = i;
        }
    }
}

impl eframe::App for LaserApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.ctx().request_repaint();
        // Escape always makes it dark, also while the greeting plays.
        if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show.safety_config().blackout = true;
        }
        if self.splash.is_some() {
            self.greeting(ui);
            return;
        }
        // Space toggles blackout, except while typing (text has spaces).
        if ui.ctx().input(|i| i.key_pressed(egui::Key::Space)) && !ui.ctx().egui_wants_keyboard_input() {
            let config = self.show.safety_config();
            config.blackout = !config.blackout;
        }
        self.handle_drops(ui.ctx());
        self.handle_midi();
        let audio = self.engine.as_ref().map(|e| *e.features.lock()).unwrap_or_default();
        self.show.zone_draft = self.zone_dialog.proposed().cloned();
        self.songs.tick(&mut self.show);
        self.run_show(&audio);

        // A limit, or long lines of text push the panel over the simulator.
        egui::Panel::left("controls").default_size(340.0).size_range(300.0..=460.0).resizable(true).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui, &audio));
        });
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.simulator(ui, &audio));
        self.remember(ui.ctx());
    }

    fn on_exit(&mut self) {
        // Real lasers off before anything else is taken apart.
        self.outputs = Outputs::default();
        lasercube::stop_all();
    }
}

/// The beam: additive glow (premultiplied colours with alpha 0 add up).
/// `power` dims the drawing only; it changes nothing about the frame.
fn draw_beam(painter: &egui::Painter, frame: &SafeFrame, to_screen: impl Fn(f32, f32) -> Pos2, show_blank: bool, power: f32) {
    for w in frame.points().windows(2) {
        let (a, b) = (w[0], w[1]);
        let (pa, pb) = (to_screen(a.x, a.y), to_screen(b.x, b.y));
        if a.is_lit() && b.is_lit() {
            let c = b.color;
            let glow = |k: f32| {
                let k = k * power;
                Color32::from_rgba_premultiplied(
                    (c.r * 255.0 * k) as u8,
                    (c.g * 255.0 * k) as u8,
                    (c.b * 255.0 * k) as u8,
                    0,
                )
            };
            painter.line_segment([pa, pb], UiStroke::new(9.0, glow(0.06)));
            painter.line_segment([pa, pb], UiStroke::new(4.0, glow(0.22)));
            painter.line_segment([pa, pb], UiStroke::new(1.6, glow(0.9)));
        } else if show_blank {
            painter.line_segment([pa, pb], UiStroke::new(0.5, Color32::from_gray(45)));
        }
    }
}

/// The beams in fog: a faint ray from where the laser stands to its picture.
fn draw_fog(painter: &egui::Painter, frame: &SafeFrame, from: Pos2, to_screen: impl Fn(f32, f32) -> Pos2, power: f32) {
    for p in frame.points().iter().step_by(3).filter(|p| p.is_lit()) {
        let part = |c: f32| (c * 255.0 * 0.05 * power) as u8;
        let color = Color32::from_rgba_premultiplied(part(p.color.r), part(p.color.g), part(p.color.b), 0);
        painter.line_segment([from, to_screen(p.x, p.y)], UiStroke::new(1.5, color));
    }
}
