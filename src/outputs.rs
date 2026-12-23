//! The app's side of the real lasers: finding them, saying which one is
//! which, and switching the output on and off. The points themselves go from
//! the safety stage straight to `lasercube`.
//!
//! The output is off at every start and never remembered. Switching it on
//! also switches blackout on and turns the brightness down, so the first
//! light is always one a human asked for, and a weak one.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, Color32, RichText};

use crate::lasercube::{Cube, CubeOutput, LinkState, search};
use crate::safety::{DeviceId, LaserOutput};
use crate::show::ShowEngine;

/// Brightness limit when the output is switched on.
const FIRST_LIGHT: f32 = 0.1;

const RED: Color32 = Color32::from_rgb(255, 80, 80);
const GREEN: Color32 = Color32::from_rgb(90, 200, 90);

#[derive(Default)]
pub struct Outputs {
    found: Vec<Cube>,
    searching: Option<Receiver<Result<Vec<Cube>, String>>>,
    /// What the last search has to say.
    note: Option<String>,
    /// Asked directly, for networks that swallow broadcasts.
    address: String,
    live: bool,
    outputs: Vec<CubeOutput>,
}

impl Outputs {
    /// True while real lasers may get light.
    pub fn live(&self) -> bool {
        self.live
    }

    /// Hands each new picture to the laser it was made for. Call it after
    /// every tick of the show.
    pub fn tick(&mut self, show: &ShowEngine) {
        for laser in show.lasers().iter().filter(|l| l.fresh()) {
            let Some(device) = laser.safety().device() else { continue };
            if let Some(output) = self.outputs.iter_mut().find(|o| o.device() == device) {
                // A failure is kept in its state and shown there.
                output.send(laser.picture()).ok();
            }
        }
    }

    /// One line for the bottom of the simulator.
    pub fn summary(&self) -> String {
        if !self.live {
            return "Simulator (Laser-Ausgabe aus)".into();
        }
        let playing = self.outputs.iter().filter(|o| o.state() == LinkState::Playing).count();
        format!("LASER-AUSGABE AN · {playing} von {} leuchten", self.outputs.len())
    }

    fn start_search(&mut self) {
        if self.searching.is_some() {
            return;
        }
        let (done, result) = channel();
        let also = self.address.clone();
        std::thread::spawn(move || done.send(search(&also)).ok());
        self.searching = Some(result);
        self.note = None;
    }

    fn finish_search(&mut self, show: &ShowEngine) {
        let Some(result) = &self.searching else { return };
        match result.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok(cubes)) => {
                self.note = cubes.is_empty().then(|| "Kein LaserCube gefunden. Ist er an und im selben Netz? Läuft LaserOS noch? Fragt der Computer, ob endlaser ins lokale Netzwerk darf, erlaube es.".into());
                self.found = cubes;
                if self.live {
                    self.connect(show);
                }
            }
            Ok(Err(why)) => self.note = Some(why),
            Err(TryRecvError::Disconnected) => self.note = Some("Die Suche wurde abgebrochen.".into()),
        }
        self.searching = None;
    }

    /// Connects every laser that has a device and is not connected yet.
    fn connect(&mut self, show: &ShowEngine) {
        for device in show.lasers().iter().filter_map(|l| l.safety().device()) {
            if self.outputs.iter().any(|o| o.device() == device) {
                continue;
            }
            if let Some(cube) = self.found.iter().find(|c| c.device == device) {
                match CubeOutput::connect(cube) {
                    Ok(output) => self.outputs.push(output),
                    Err(e) => self.note = Some(format!("Verbinden ging nicht: {e}")),
                }
            }
        }
    }

    /// Dark and dimmed, before anything may shine.
    fn prepare(show: &mut ShowEngine) {
        let config = show.safety_config();
        config.blackout = true;
        config.max_brightness = config.max_brightness.min(FIRST_LIGHT);
    }

    /// Which real laser belongs to laser `idx`.
    pub fn device_controls(&mut self, ui: &mut egui::Ui, show: &mut ShowEngine, idx: usize) {
        self.finish_search(show);
        let now = show.lasers()[idx].safety().device();
        let found = self.found.clone();
        let name = |device: DeviceId| match found.iter().find(|c| c.device == device) {
            Some(c) => format!("{} · {} · {}", c.info.model, c.address, &device.to_string()[6..]),
            None => format!("nicht gefunden · {}", &device.to_string()[6..]),
        };
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.label("Gerät");
            egui::ComboBox::from_id_salt("device").width((ui.available_width() - 80.0).max(100.0)).selected_text(now.map_or("nur Simulator".into(), name)).show_ui(ui, |ui| {
                if ui.selectable_label(now.is_none(), "nur Simulator").clicked() {
                    pick = Some(None);
                }
                for cube in &found {
                    let taken = show.lasers().iter().enumerate().any(|(i, l)| i != idx && l.safety().device() == Some(cube.device));
                    let label = if taken { format!("{} (schon vergeben)", name(cube.device)) } else { name(cube.device) };
                    if ui.add_enabled(!taken, egui::Button::selectable(now == Some(cube.device), label)).clicked() {
                        pick = Some(Some(cube.device));
                    }
                }
            });
            if self.searching.is_some() {
                ui.spinner();
            } else if ui.button("Suchen").on_hover_text("LaserCubes im Netzwerk suchen").clicked() {
                self.start_search();
            }
        });
        ui.horizontal(|ui| {
            ui.small("Adresse, falls nichts gefunden wird:");
            ui.add(egui::TextEdit::singleline(&mut self.address).hint_text("192.168.1.50").desired_width(100.0));
        });
        if let Some(note) = &self.note {
            ui.small(note);
        }
        if let Some(device) = pick
            && device != now
        {
            // Whoever had it before is switched off first.
            self.outputs.retain(|o| Some(o.device()) != now);
            show.set_device(idx, device);
            if self.live {
                self.connect(show);
            }
        }
        let Some(output) = now.and_then(|d| self.outputs.iter().find(|o| o.device() == d)) else { return };
        let info = output.info();
        let battery = info.battery.map_or("lädt".into(), |b| format!("Akku {b} %"));
        ui.small(format!("Firmware {}.{} · {battery} · {} °C", info.firmware.0, info.firmware.1, info.celsius));
    }

    /// The switch for all real lasers.
    pub fn switch(&mut self, ui: &mut egui::Ui, show: &mut ShowEngine) {
        self.finish_search(show);
        // A laser that has been removed or given another device lets go.
        let used: Vec<DeviceId> = show.lasers().iter().filter_map(|l| l.safety().device()).collect();
        self.outputs.retain(|o| used.contains(&o.device()));

        let (text, color) = if self.live { ("Laser-Ausgabe ausschalten", Color32::from_rgb(110, 60, 20)) } else { ("Laser-Ausgabe einschalten …", Color32::from_gray(60)) };
        let button = egui::Button::new(RichText::new(text).strong()).fill(color);
        if ui.add_enabled(self.live || !used.is_empty(), button).on_disabled_hover_text("Ordne zuerst unter „Laser“ ein Gerät zu.").clicked() {
            self.live = !self.live;
            Self::prepare(show);
            if self.live {
                self.connect(show);
                if self.outputs.len() < used.len() {
                    self.start_search();
                }
            } else {
                self.outputs.clear(); // switches them off
            }
        }
        if !self.live {
            return;
        }
        ui.colored_label(Color32::YELLOW, "Echte Laser sind verbunden. Not-Aus in die Hand, niemand im Strahl!");
        let mut again = false;
        for (i, laser) in show.lasers().iter().enumerate() {
            let Some(device) = laser.safety().device() else { continue };
            let approved = laser.safety().zone_approved();
            let (text, color) = match self.outputs.iter().find(|o| o.device() == device).map(CubeOutput::state) {
                None if self.searching.is_some() => ("wird gesucht …".to_string(), Color32::GRAY),
                None => ("nicht gefunden".into(), RED),
                Some(LinkState::Connecting) => ("verbindet …".into(), Color32::GRAY),
                Some(LinkState::Dark) if !approved => ("dunkel: Zone noch nicht bestätigt".into(), Color32::YELLOW),
                Some(LinkState::Dark) => ("bereit, dunkel".into(), GREEN),
                Some(LinkState::Playing) => ("LEUCHTET".into(), Color32::from_rgb(255, 170, 60)),
                Some(LinkState::Failed(why)) => (why, RED),
            };
            again |= color == RED;
            ui.colored_label(color, format!("{} {}: {text}", i + 1, laser.setup.name));
        }
        if again && self.searching.is_none() && ui.button("Neu verbinden (startet dunkel)").clicked() {
            Self::prepare(show);
            self.outputs.retain(|o| !matches!(o.state(), LinkState::Failed(_)));
            self.start_search();
        }
    }
}
