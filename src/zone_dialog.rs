//! The dialog that changes a laser's safety zone: the only place in the app
//! that does. It passes on what a human entered and fills in nothing itself.
//! It says which laser it is about, and a request it has begun is dropped as
//! soon as another laser is chosen.
//! This is a safety file like `safety.rs` (see AGENTS.md).

use eframe::egui::{self, Color32};

use crate::safety::{LaserId, MAX_DEAD_AREAS, ZONE_PHRASE, Zone, ZoneBlocker, ZoneRequest};
use crate::show::ShowEngine;

#[derive(Default)]
pub struct ZoneDialog {
    /// The request being put together, while the dialog is open.
    draft: Option<ZoneRequest>,
    /// What became of the last request, and which laser it was about.
    note: Option<(LaserId, String)>,
}

impl ZoneDialog {
    /// The zone being proposed and for which laser, for the simulator and that
    /// laser to outline.
    pub fn proposed(&self) -> Option<&ZoneRequest> {
        self.draft.as_ref()
    }

    /// The zone of the laser at `idx`.
    pub fn show(&mut self, ui: &mut egui::Ui, show: &mut ShowEngine, idx: usize) {
        let Some(laser) = show.lasers().get(idx) else { return };
        let safety = laser.safety();
        let (id, device) = (safety.laser().clone(), safety.device());
        let name = format!("Laser {} („{}“)", idx + 1, laser.setup.name);
        if self.draft.as_ref().is_some_and(|d| d.laser != id) {
            self.draft = None;
            self.note = Some((id.clone(), "Du hast einen anderen Laser gewählt. Die angefangene Änderung ist verworfen.".into()));
        }
        let red = Color32::from_rgb(255, 80, 80);
        let green = Color32::from_rgb(90, 200, 90);
        if self.draft.as_ref().is_some_and(|d| d.device != device) {
            self.draft = None;
            self.note = Some((id.clone(), "Der Laser hat jetzt ein anderes Gerät. Die angefangene Änderung ist verworfen.".into()));
        }
        let zone = safety.zone();
        ui.strong(format!("Zone von {name}"));
        ui.label(format!("links {:.2} · rechts {:.2} · unten {:.2} · oben {:.2}", zone.x0, zone.x1, zone.y0, zone.y1));
        if !safety.dead().is_empty() {
            ui.label(format!("Tote Bereiche darin: {}", safety.dead().len()));
        }
        if let Some(why) = safety.zone_problem() {
            ui.colored_label(red, format!("{why}. Alles bleibt dunkel, bis die Zone neu gesetzt ist."));
        } else if safety.zone_approved() {
            ui.colored_label(green, "Zone von einem Menschen gesetzt und gespeichert.");
            match device {
                Some(device) => ui.colored_label(green, format!("Sie gilt für Gerät {device}.")),
                None => ui.colored_label(Color32::YELLOW, "Kein Gerät zugeordnet: nur Simulator, kein Laser."),
            };
        } else if let Some(device) = device {
            ui.colored_label(Color32::YELLOW, format!("Für Gerät {device} noch nicht bestätigt: Dieser Laser bleibt dunkel."));
        } else {
            ui.colored_label(Color32::YELLOW, "Standard-Zone, noch nicht bestätigt: nur Simulator, kein Laser.");
        }

        let Some(draft) = &mut self.draft else {
            if ui.button("Zone ändern …").clicked() {
                // Never pre-filled: the human types and ticks every time.
                let (zone, dead) = safety.first_draft();
                self.draft = Some(ZoneRequest { laser: id, device, zone, dead, typed: String::new(), area_checked: false });
                self.note = None;
            }
            if let Some((_, note)) = self.note.as_ref().filter(|(about, _)| *about == *show.lasers()[idx].safety().laser()) {
                ui.small(note);
            }
            return;
        };
        let blockers = safety.zone_blockers(draft);
        let (mut take, mut cancel) = (false, false);
        ui.group(|ui| {
            ui.label(format!("Neue Zone für {name}, gelb im Simulator"));
            ui.add(egui::Slider::new(&mut draft.zone.x0, -1.0..=1.0).text("links"));
            ui.add(egui::Slider::new(&mut draft.zone.x1, -1.0..=1.0).text("rechts"));
            ui.add(egui::Slider::new(&mut draft.zone.y0, -1.0..=1.0).text("unten"));
            ui.add(egui::Slider::new(&mut draft.zone.y1, -1.0..=1.0).text("oben"));
            ui.small("Dieser Laser zeigt jetzt die Umrisse, alle anderen sind dunkel. Was über die geltende Zone hinausragt, siehst du auf der Wand erst, wenn du es bestätigt hast.");
            ui.separator();
            ui.label("Tote Bereiche: Hier leuchtet der Laser nie");
            let mut remove = None;
            for (i, area) in draft.dead.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(format!("Toter Bereich {}", i + 1));
                        if ui.small_button("Entfernen").clicked() {
                            remove = Some(i);
                        }
                    });
                    ui.add(egui::Slider::new(&mut area.x0, -1.0..=1.0).text("links"));
                    ui.add(egui::Slider::new(&mut area.x1, -1.0..=1.0).text("rechts"));
                    ui.add(egui::Slider::new(&mut area.y0, -1.0..=1.0).text("unten"));
                    ui.add(egui::Slider::new(&mut area.y1, -1.0..=1.0).text("oben"));
                });
            }
            if let Some(i) = remove {
                draft.dead.remove(i);
            }
            if ui.add_enabled(draft.dead.len() < MAX_DEAD_AREAS, egui::Button::new("+ Toter Bereich")).clicked() {
                let (x, y) = ((draft.zone.x0 + draft.zone.x1) / 2.0, (draft.zone.y0 + draft.zone.y1) / 2.0);
                draft.dead.push(Zone { x0: x - 0.1, y0: y - 0.1, x1: x + 0.1, y1: y + 0.1 });
            }
            for blocker in &blockers {
                match blocker {
                    ZoneBlocker::BadZone(e) => drop(ui.colored_label(red, format!("Die Zone {e}."))),
                    ZoneBlocker::BadDeadArea(i, e) => drop(ui.colored_label(red, format!("Toter Bereich {} {e}.", i + 1))),
                    _ => {}
                }
            }
            ui.separator();
            ui.label("Drei Freigaben, alle nötig:");
            let dark = !blockers.contains(&ZoneBlocker::BlackoutOff);
            // Words, no check marks: the app's font has no glyph for them.
            let (text, color) = if dark {
                ("1. Erledigt: Blackout ist an, alle Laser sind dunkel", green)
            } else {
                ("1. Fehlt noch: Blackout einschalten, damit alle Laser dunkel sind", red)
            };
            ui.colored_label(color, text);
            ui.label(format!("2. Tippe genau: {ZONE_PHRASE}"));
            ui.text_edit_singleline(&mut draft.typed);
            ui.checkbox(&mut draft.area_checked, format!("3. Ich habe den neuen Bereich von {name} geprüft: Wo Licht hinkommt, ist niemand, auch nicht über Spiegelungen."));
            ui.horizontal(|ui| {
                take = ui.add_enabled(blockers.is_empty(), egui::Button::new("Zone übernehmen")).clicked();
                cancel = ui.button("Abbrechen").clicked();
            });
        });
        if take {
            let note = match show.change_zone(idx, draft) {
                Ok(()) => "Neue Zone gespeichert. Blackout ist noch an.".into(),
                Err(blockers) if blockers.contains(&ZoneBlocker::NotStored) => "Nicht übernommen: Die Zone ließ sich nicht speichern.".into(),
                Err(_) => "Nicht übernommen: Es fehlt eine Freigabe.".into(),
            };
            self.note = Some((id, note));
            self.draft = None;
        } else if cancel {
            self.draft = None;
            self.note = Some((id, "Abgebrochen. Die Zone ist unverändert.".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lasers::{LaserSetup, Size};
    use crate::safety::DeviceId;

    const WALL: Zone = Zone { x0: -0.3, y0: 0.1, x1: 0.4, y1: 0.6 };

    /// Draws the dialog for the laser at `idx` without a window and presses
    /// one of its buttons. Gives back every text it showed at first.
    fn press(ctx: &egui::Context, dialog: &mut ZoneDialog, show: &mut ShowEngine, idx: usize, button: &str) -> String {
        let find = |out: &egui::FullOutput| {
            out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == button => Some(t.visual_bounding_rect().center()),
                _ => None,
            })
        };
        let mut frame = |events: Vec<egui::Event>| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 3000.0));
            let mut out = ctx.run_ui(egui::RawInput { events, screen_rect: Some(screen), ..Default::default() }, |ui| dialog.show(ui, show, idx));
            out.textures_delta.clear(); // nothing is painted here
            out
        };
        let texts = |out: egui::FullOutput| -> String {
            let text = |s: &egui::epaint::ClippedShape| if let egui::Shape::Text(t) = &s.shape { t.galley.text().to_string() + "\n" } else { String::new() };
            out.shapes.iter().map(text).collect()
        };
        let shown = texts(frame(vec![]));
        let pos = find(&frame(vec![])).unwrap_or_else(|| panic!("no button {button:?}"));
        for pressed in [true, false] {
            let click = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(pos), click]);
        }
        shown
    }

    /// What a human types and ticks.
    fn fill_in(dialog: &mut ZoneDialog, zone: Zone) {
        let draft = dialog.draft.as_mut().expect("the dialog is open");
        (draft.zone, draft.typed, draft.area_checked) = (zone, ZONE_PHRASE.into(), true);
    }

    #[test]
    fn the_dialog_changes_only_the_laser_it_names() {
        let ctx = egui::Context::default();
        let (mut dialog, mut show) = (ZoneDialog::default(), ShowEngine::default());
        show.add_laser(LaserSetup::new("Balkon", Size::Large, 1.0));
        show.safety_config().blackout = true;
        show.frame(0.0, &Default::default());

        let shown = press(&ctx, &mut dialog, &mut show, 1, "Zone ändern …");
        assert!(shown.contains("Laser 2 („Balkon“)"), "{shown}");
        fill_in(&mut dialog, WALL);
        assert!(dialog.proposed().is_some_and(|d| d.laser == *show.lasers()[1].safety().laser() && d.zone == WALL));
        let shown = press(&ctx, &mut dialog, &mut show, 1, "Zone übernehmen");
        assert_eq!(shown.matches("Laser 2 („Balkon“)").count(), 3, "above, over the sliders and in the third approval: {shown}");

        let zones: Vec<_> = show.lasers().iter().map(|l| (l.safety().zone(), l.safety().zone_approved())).collect();
        assert_eq!(zones, [(Zone::STANDARD, false), (WALL, true)]);
    }

    #[test]
    fn dead_areas_need_the_same_approvals() {
        let ctx = egui::Context::default();
        let (mut dialog, mut show) = (ZoneDialog::default(), ShowEngine::default());
        show.safety_config().blackout = true;
        press(&ctx, &mut dialog, &mut show, 0, "Zone ändern …");
        press(&ctx, &mut dialog, &mut show, 0, "+ Toter Bereich");
        press(&ctx, &mut dialog, &mut show, 0, "Zone übernehmen");
        assert!(show.safety().dead().is_empty(), "nothing typed, nothing ticked");
        fill_in(&mut dialog, Zone::STANDARD);
        press(&ctx, &mut dialog, &mut show, 0, "Zone übernehmen");
        assert_eq!(show.safety().dead().len(), 1);

        // Taking one away lets light in, so that needs them as well.
        press(&ctx, &mut dialog, &mut show, 0, "Zone ändern …");
        press(&ctx, &mut dialog, &mut show, 0, "Entfernen");
        press(&ctx, &mut dialog, &mut show, 0, "Zone übernehmen");
        assert_eq!(show.safety().dead().len(), 1);
        press(&ctx, &mut dialog, &mut show, 0, "Abbrechen");
        assert_eq!(show.safety().dead().len(), 1);
    }

    #[test]
    fn another_device_drops_what_was_entered_and_starts_small() {
        let ctx = egui::Context::default();
        let (mut dialog, mut show) = (ZoneDialog::default(), ShowEngine::default());
        press(&ctx, &mut dialog, &mut show, 0, "Zone ändern …");
        fill_in(&mut dialog, WALL);
        show.set_device(0, DeviceId::parse("0A1B2C3D4E5F"));
        press(&ctx, &mut dialog, &mut show, 0, "Zone ändern …");
        let draft = dialog.proposed().unwrap();
        assert!(draft.zone == Zone::START && draft.typed.is_empty() && !draft.area_checked);
    }

    #[test]
    fn choosing_another_laser_drops_what_was_entered() {
        let ctx = egui::Context::default();
        let (mut dialog, mut show) = (ZoneDialog::default(), ShowEngine::default());
        for name in ["b", "c"] {
            show.add_laser(LaserSetup::new(name, Size::Large, 1.0));
        }
        show.safety_config().blackout = true;
        show.frame(0.0, &Default::default());
        // Filled in completely for one laser, then the other one is shown:
        // the button there opens an empty dialog.
        press(&ctx, &mut dialog, &mut show, 0, "Zone ändern …");
        fill_in(&mut dialog, WALL);
        press(&ctx, &mut dialog, &mut show, 1, "Zone ändern …");
        assert!(dialog.draft.as_ref().is_some_and(|d| d.typed.is_empty() && !d.area_checked && d.laser == *show.lasers()[1].safety().laser()));

        // The laser is removed and another one moves to its position.
        fill_in(&mut dialog, WALL);
        show.remove_laser(1);
        press(&ctx, &mut dialog, &mut show, 1, "Zone ändern …");
        assert!(dialog.draft.as_ref().is_some_and(|d| d.typed.is_empty() && !d.area_checked));
        assert!(show.lasers().iter().all(|l| l.safety().zone() == Zone::STANDARD && !l.safety().zone_approved()));
    }

    #[test]
    fn the_dialog_needs_the_human_for_every_step() {
        let ctx = egui::Context::default();
        let (mut dialog, mut show) = (ZoneDialog::default(), ShowEngine::default());
        press(&ctx, &mut dialog, &mut show, 0, "Zone ändern …");
        let draft = dialog.draft.as_mut().expect("the dialog is open");
        assert!(draft.typed.is_empty() && !draft.area_checked, "nothing is filled in beforehand");

        // A smaller zone, but no approval given: the button does nothing.
        draft.zone = WALL;
        press(&ctx, &mut dialog, &mut show, 0, "Zone übernehmen");
        assert_eq!(show.safety().zone(), Zone::STANDARD);
        assert!(dialog.draft.is_some());

        // Typed and ticked, but the laser is not dark: still nothing.
        let draft = dialog.draft.as_mut().unwrap();
        draft.typed = ZONE_PHRASE.into();
        draft.area_checked = true;
        press(&ctx, &mut dialog, &mut show, 0, "Zone übernehmen");
        assert_eq!(show.safety().zone(), Zone::STANDARD);

        show.safety_config().blackout = true;
        press(&ctx, &mut dialog, &mut show, 0, "Zone übernehmen");
        assert_eq!(show.safety().zone(), WALL);
        assert!(show.safety().config.blackout && dialog.draft.is_none());

        // Opened again, it starts from scratch.
        press(&ctx, &mut dialog, &mut show, 0, "Zone ändern …");
        assert!(dialog.draft.as_ref().is_some_and(|d| d.typed.is_empty() && !d.area_checked));
        press(&ctx, &mut dialog, &mut show, 0, "Abbrechen");
        assert_eq!(show.safety().zone(), WALL);
    }
}
