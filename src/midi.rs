//! MIDI input. A background thread re-scans the ports about once a second, so plugging a keyboard
//! in or out is noticed without restarting. Every input is opened; messages go straight into the
//! audio queue from the MIDI callback thread, never through the UI.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use midir::{MidiInput, MidiInputConnection};

use crate::shared::{EventSender, Msg, Shared, note_name};

const SCAN_INTERVAL: Duration = Duration::from_secs(1);

/// MIDI channel 10 (index 9) carries drum pads on most controllers. It is shown but not played as
/// pitched notes.
const DRUM_CHANNEL: u8 = 9;

/// Turns raw MIDI bytes into a channel (0..15) and a message we act on.
pub fn parse(bytes: &[u8]) -> Option<(u8, Msg)> {
    let (&status, data) = bytes.split_first()?;
    let channel = status & 0x0F;
    let msg = match (status & 0xF0, data) {
        (0x90, [note, velocity, ..]) if *velocity > 0 => {
            Msg::NoteOn { note: *note & 0x7F, velocity: *velocity & 0x7F }
        }
        (0x90, [note, _, ..]) | (0x80, [note, _, ..]) => Msg::NoteOff { note: *note & 0x7F },
        (0xB0, [64, value, ..]) => Msg::Sustain(*value >= 64),
        (0xB0, [120 | 123, _, ..]) => Msg::AllNotesOff,
        _ => return None,
    };
    Some((channel, msg))
}

fn describe(channel: u8, msg: Msg) -> String {
    let channel = channel + 1;
    match msg {
        Msg::NoteOn { note, velocity } => {
            format!("ch{channel} note on {} velocity {velocity}", note_name(note))
        }
        Msg::NoteOff { note } => format!("ch{channel} note off {}", note_name(note)),
        Msg::Sustain(down) => format!("ch{channel} sustain pedal {}", if down { "down" } else { "up" }),
        Msg::AllNotesOff => format!("ch{channel} all notes off"),
    }
}

fn handle_message(shared: &Shared, sender: &Mutex<EventSender>, source: &str, bytes: &[u8]) {
    let Some((channel, msg)) = parse(bytes) else {
        return;
    };

    let mut text = describe(channel, msg);
    if channel == DRUM_CHANNEL {
        text.push_str(" (drum channel, not played)");
    } else if let Ok(mut sender) = sender.lock() {
        sender.send(msg);
    }
    if let Ok(mut last) = shared.last_midi.lock() {
        *last = format!("{source}: {text}");
    }
}

/// Starts the scanner thread. `sender` is shared by every connected input.
pub fn spawn(shared: Arc<Shared>, sender: EventSender) {
    let sender = Arc::new(Mutex::new(sender));
    let result = thread::Builder::new().name("midi-scan".into()).spawn(move || scan_loop(&shared, &sender));
    if let Err(error) = result {
        eprintln!("Could not start the MIDI thread: {error}");
    }
}

fn scan_loop(shared: &Arc<Shared>, sender: &Arc<Mutex<EventSender>>) {
    let mut connections: HashMap<String, MidiInputConnection<()>> = HashMap::new();
    loop {
        // A fresh CoreMIDI client every scan: a client kept alive in a thread without a run loop
        // can keep showing the device list from when it was created, and never see a keyboard that
        // is plugged in later.
        let lister = match MidiInput::new("style-player-scan") {
            Ok(lister) => lister,
            Err(error) => {
                *shared.midi_status.lock().unwrap() = format!("MIDI is unavailable: {error}");
                thread::sleep(SCAN_INTERVAL);
                continue;
            }
        };
        let ports = lister.ports();
        let present: Vec<(String, String)> = ports
            .iter()
            .map(|port| {
                (port.id(), lister.port_name(port).unwrap_or_else(|_| String::from("(unnamed port)")))
            })
            .collect();

        // Forget keyboards that were unplugged (dropping the connection closes it).
        connections.retain(|id, _| present.iter().any(|(present_id, _)| present_id == id));

        let mut problems = Vec::new();
        for (port, (id, name)) in ports.iter().zip(&present) {
            if connections.contains_key(id) {
                continue;
            }
            let input = match MidiInput::new("style-player-in") {
                Ok(input) => input,
                Err(error) => {
                    problems.push(format!("{name}: {error}"));
                    continue;
                }
            };
            let (callback_shared, callback_sender, source) =
                (Arc::clone(shared), Arc::clone(sender), name.clone());
            match input.connect(
                port,
                "style-player-in",
                move |_timestamp, bytes, ()| {
                    handle_message(&callback_shared, &callback_sender, &source, bytes)
                },
                (),
            ) {
                Ok(connection) => {
                    connections.insert(id.clone(), connection);
                }
                Err(error) => problems.push(format!("{name}: {error}")),
            }
        }

        let connected: Vec<String> = present
            .iter()
            .filter(|(id, _)| connections.contains_key(id))
            .map(|(_, name)| name.clone())
            .collect();
        *shared.midi_inputs.lock().unwrap() = present.iter().map(|(_, name)| name.clone()).collect();
        *shared.midi_status.lock().unwrap() = if !problems.is_empty() {
            format!("Could not open: {}", problems.join("; "))
        } else if present.is_empty() {
            String::from("No MIDI keyboard detected. Plug one in; it is picked up automatically.")
        } else {
            format!("Listening on {} input(s)", connected.len())
        };
        *shared.midi_connected.lock().unwrap() = connected;

        thread::sleep(SCAN_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_on_and_off_are_parsed_with_their_channel() {
        assert_eq!(parse(&[0x90, 60, 100]), Some((0, Msg::NoteOn { note: 60, velocity: 100 })));
        assert_eq!(parse(&[0x83, 60, 0]), Some((3, Msg::NoteOff { note: 60 })));
    }

    #[test]
    fn note_on_with_zero_velocity_is_a_note_off() {
        assert_eq!(parse(&[0x90, 64, 0]), Some((0, Msg::NoteOff { note: 64 })));
    }

    #[test]
    fn sustain_pedal_switches_at_64() {
        assert_eq!(parse(&[0xB0, 64, 127]), Some((0, Msg::Sustain(true))));
        assert_eq!(parse(&[0xB0, 64, 63]), Some((0, Msg::Sustain(false))));
    }

    #[test]
    fn all_notes_off_controllers_are_recognised() {
        assert_eq!(parse(&[0xB1, 123, 0]), Some((1, Msg::AllNotesOff)));
        assert_eq!(parse(&[0xB1, 120, 0]), Some((1, Msg::AllNotesOff)));
    }

    #[test]
    fn other_and_truncated_messages_are_ignored() {
        assert_eq!(parse(&[0xE0, 0, 64]), None); // pitch bend
        assert_eq!(parse(&[0xB0, 1, 50]), None); // modulation
        assert_eq!(parse(&[0x90, 60]), None);
        assert_eq!(parse(&[]), None);
    }
}
