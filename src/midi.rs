//! MIDI input: knobs (control change) and pads/keys (note on).

use crossbeam_channel::{Receiver, unbounded};
use midir::{Ignore, MidiInput, MidiInputConnection};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MidiEvent {
    ControlChange { channel: u8, cc: u8, value: u8 },
    NoteOn { channel: u8, note: u8, velocity: u8 },
}

/// Decodes one raw MIDI message. Note-on with velocity 0 is a note-off.
pub fn parse(msg: &[u8]) -> Option<MidiEvent> {
    let (&status, data) = msg.split_first()?;
    let channel = status & 0x0f;
    match (status & 0xf0, data) {
        (0xb0, [cc, value, ..]) => Some(MidiEvent::ControlChange { channel, cc: *cc, value: *value }),
        (0x90, [note, velocity, ..]) if *velocity > 0 => {
            Some(MidiEvent::NoteOn { channel, note: *note, velocity: *velocity })
        }
        _ => None,
    }
}

pub fn list_ports() -> Vec<String> {
    let Ok(input) = MidiInput::new("endlaser-scan") else { return Vec::new() };
    input.ports().iter().filter_map(|p| input.port_name(p).ok()).collect()
}

pub struct MidiConnection {
    pub name: String,
    pub events: Receiver<MidiEvent>,
    _conn: MidiInputConnection<()>,
}

pub fn connect(port_name: &str) -> anyhow::Result<MidiConnection> {
    let mut input = MidiInput::new("endlaser")?;
    input.ignore(Ignore::All);
    let port = input
        .ports()
        .into_iter()
        .find(|p| input.port_name(p).ok().as_deref() == Some(port_name))
        .ok_or_else(|| anyhow::anyhow!("MIDI-Port {port_name} nicht gefunden"))?;
    let (tx, rx) = unbounded();
    let conn = input
        .connect(
            &port,
            "endlaser-in",
            move |_, msg, _| {
                if let Some(ev) = parse(msg) {
                    let _ = tx.send(ev);
                }
            },
            (),
        )
        .map_err(|e| anyhow::anyhow!("MIDI-Verbindung fehlgeschlagen: {e}"))?;
    Ok(MidiConnection { name: port_name.to_string(), events: rx, _conn: conn })
}

/// Binds knobs to parameters by learning: the first knob turned becomes
/// parameter 1, the next new one parameter 2, and so on.
#[derive(Default)]
pub struct KnobLearn {
    pub bound: Vec<(u8, u8)>, // (channel, cc) per parameter slot
}

impl KnobLearn {
    /// Returns the parameter slot for a knob, binding it if there is room.
    pub fn slot(&mut self, channel: u8, cc: u8, slots: usize) -> Option<usize> {
        if let Some(i) = self.bound.iter().position(|&b| b == (channel, cc)) {
            return Some(i);
        }
        if self.bound.len() < slots {
            self.bound.push((channel, cc));
            return Some(self.bound.len() - 1);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_messages() {
        assert_eq!(parse(&[0xb1, 48, 100]), Some(MidiEvent::ControlChange { channel: 1, cc: 48, value: 100 }));
        assert_eq!(parse(&[0x90, 60, 90]), Some(MidiEvent::NoteOn { channel: 0, note: 60, velocity: 90 }));
        assert_eq!(parse(&[0x90, 60, 0]), None, "velocity 0 is note-off");
        assert_eq!(parse(&[0x80, 60, 0]), None);
        assert_eq!(parse(&[0xb0]), None);
    }

    #[test]
    fn learns_knobs_in_order() {
        let mut l = KnobLearn::default();
        assert_eq!(l.slot(0, 48, 2), Some(0));
        assert_eq!(l.slot(0, 49, 2), Some(1));
        assert_eq!(l.slot(0, 48, 2), Some(0));
        assert_eq!(l.slot(0, 50, 2), None, "no free slot");
    }
}
