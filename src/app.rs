//! The window: MIDI status, sound settings, a latency readout and the keyboard.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use cpal::Stream;
use eframe::egui::{self, Color32, RichText};

use crate::keyboard;
use crate::shared::{EventSender, Msg, Shared, Waveform};

pub struct App {
    shared: Arc<Shared>,
    /// Kept alive so the sound keeps playing; never read.
    _stream: Option<Stream>,
    ui_sender: Option<EventSender>,
    held_note: Option<u8>,
    quit_at: Option<Instant>,
}

impl App {
    pub fn new(
        shared: Arc<Shared>,
        stream: Option<Stream>,
        ui_sender: Option<EventSender>,
        quit_after: Option<Duration>,
    ) -> App {
        App {
            shared,
            _stream: stream,
            ui_sender,
            held_note: None,
            quit_at: quit_after.map(|delay| Instant::now() + delay),
        }
    }

    fn midi_panel(&self, ui: &mut egui::Ui) {
        ui.label(RichText::new("MIDI keyboard").strong());
        let inputs = self.shared.midi_inputs.lock().unwrap().clone();
        let connected = self.shared.midi_connected.lock().unwrap().clone();
        for name in &inputs {
            let is_connected = connected.contains(name);
            ui.horizontal(|ui| {
                // Drawn as a shape: egui's built-in font has no dot character, and a missing
                // glyph is a panic in egui 0.38.
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                if is_connected {
                    ui.painter().circle_filled(rect.center(), 5.0, Color32::from_rgb(61, 220, 132));
                } else {
                    let outline = egui::Stroke::new(1.5, Color32::from_rgb(255, 77, 77));
                    ui.painter().circle_stroke(rect.center(), 4.5, outline);
                }
                ui.label(name);
            });
        }
        ui.label(self.shared.midi_status.lock().unwrap().as_str());
        let last = self.shared.last_midi.lock().unwrap().clone();
        ui.add_space(4.0);
        ui.label(RichText::new("Last message").weak());
        ui.monospace(if last.is_empty() { "(none yet, press a key)" } else { last.as_str() });
        ui.label(if self.shared.sustain_down() { "Sustain pedal: down" } else { "Sustain pedal: up" });
    }

    fn sound_panel(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Sound").strong());
        let audio = self.shared.audio.lock().unwrap().clone();
        if let Some(error) = &audio.error {
            ui.colored_label(Color32::from_rgb(255, 77, 77), format!("Audio problem: {error}"));
        }
        if !audio.device.is_empty() {
            ui.label(format!("Output: {}", audio.device));
            ui.label(format!(
                "{} Hz, {} channels, {}",
                audio.sample_rate, audio.channels, audio.sample_format
            ));
        }

        let mut wave = self.shared.waveform();
        egui::ComboBox::from_label("Voice").selected_text(wave.name()).show_ui(ui, |ui| {
            for candidate in Waveform::ALL {
                ui.selectable_value(&mut wave, candidate, candidate.name());
            }
        });
        self.shared.set_waveform(wave);

        let mut volume = self.shared.volume();
        ui.add(egui::Slider::new(&mut volume, 0.0..=1.0).text("Volume"));
        self.shared.set_volume(volume);

        ui.label(format!("Voices sounding: {}", self.shared.active_voices.load(Relaxed)));
        if ui.button("All notes off").clicked()
            && let Some(sender) = self.ui_sender.as_mut()
        {
            sender.send(Msg::AllNotesOff);
        }
    }

    fn latency_panel(&self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Latency").strong());
        let audio = self.shared.audio.lock().unwrap().clone();
        let frames = self.shared.callback_frames.load(Relaxed);
        let rate = f64::from(audio.sample_rate.max(1));
        let block_ms = f64::from(frames) / rate * 1000.0;
        let delay_ms = self.shared.output_delay_us.load(Relaxed) as f64 / 1000.0;
        let wait = self.shared.latency.snapshot();

        let requested = match audio.requested_frames {
            Some(frames) => format!("asked for {frames}"),
            None => String::from("device default"),
        };
        let range =
            audio.buffer_range.map_or(String::new(), |(min, max)| format!(", device allows {min}-{max}"));
        ui.label(format!("Buffer in use: {frames} frames = {block_ms:.1} ms ({requested}{range})"));
        ui.label(format!("Driver-reported output delay: {delay_ms:.1} ms"));
        ui.label(format!(
            "MIDI to audio thread: last {:.2} ms, avg {:.2} ms, max {:.2} ms ({} notes)",
            wait.last_us as f64 / 1000.0,
            wait.avg_us as f64 / 1000.0,
            wait.max_us as f64 / 1000.0,
            wait.count
        ));
        if wait.count > 0 {
            let total = wait.avg_us as f64 / 1000.0 + delay_ms;
            ui.label(RichText::new(format!("Estimated key to speaker: about {total:.1} ms")).strong());
            ui.label(RichText::new("(plus speaker and USB, a millisecond or two)").weak());
        } else {
            ui.label(RichText::new("Play a few notes to measure.").weak());
        }
        let dropped = self.shared.dropped_events.load(Relaxed);
        if dropped > 0 {
            ui.colored_label(Color32::from_rgb(255, 77, 77), format!("{dropped} events were dropped"));
        }
        if ui.button("Reset statistics").clicked() {
            self.shared.latency.reset();
        }
    }
}

impl App {
    /// Draws the whole window. Separate from `eframe::App::ui` so tests can render it headlessly.
    fn draw(&mut self, ui: &mut egui::Ui) {
        // The window redraws about 60 times a second; this has no effect on the sound.
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        if self.quit_at.is_some_and(|at| Instant::now() >= at) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        ui.heading("Style Player - MIDI keyboard and latency test");
        ui.add_space(8.0);

        ui.columns(3, |columns| {
            self.midi_panel(&mut columns[0]);
            self.sound_panel(&mut columns[1]);
            self.latency_panel(&mut columns[2]);
        });

        ui.add_space(16.0);
        keyboard::show(ui, &self.shared, self.ui_sender.as_mut(), &mut self.held_note);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;

    use super::*;
    use crate::shared::{AudioInfo, event_queue};

    /// Renders the window with realistic sample state to `target/snapshots/window.png`, so the
    /// layout can be looked at (and so drawing code that panics fails the test suite).
    #[test]
    fn renders_the_window_to_a_png() {
        let shared = Shared::new();
        *shared.audio.lock().unwrap() = AudioInfo {
            device: "MacBook Air Speakers".into(),
            sample_rate: 48_000,
            channels: 2,
            sample_format: "F32".into(),
            buffer_range: Some((15, 4096)),
            requested_frames: Some(128),
            error: None,
        };
        let keyboards = vec![String::from("MPK mini Play")];
        *shared.midi_inputs.lock().unwrap() = keyboards.clone();
        *shared.midi_connected.lock().unwrap() = keyboards;
        *shared.midi_status.lock().unwrap() = "Listening on 1 input(s)".into();
        *shared.last_midi.lock().unwrap() = "MPK mini Play: ch1 note on G4 velocity 96".into();
        shared.callback_frames.store(128, Relaxed);
        shared.output_delay_us.store(4_900, Relaxed);
        shared.active_voices.store(3, Relaxed);
        shared.latency.record(1_300);
        shared.latency.record(900);

        let (mut sender, _consumer) = event_queue(&shared);
        for note in [60, 64, 67, 72] {
            sender.send(Msg::NoteOn { note, velocity: 96 });
        }

        let app = App::new(shared, None, None, None);
        let mut harness = Harness::builder()
            .wgpu()
            .with_size(egui::Vec2::new(1100.0, 620.0))
            .build_ui_state(|ui, app: &mut App| app.draw(ui), app);
        harness.run_steps(3);

        let image = match harness.render() {
            Ok(image) => image,
            Err(error) => {
                // Machines without a usable GPU (some CI runners) cannot render; drawing itself
                // has already run above without panicking, which is the part that matters there.
                eprintln!("skipping the PNG: {error}");
                return;
            }
        };
        std::fs::create_dir_all("target/snapshots").unwrap();
        image.save("target/snapshots/window.png").unwrap();

        // Not a blank frame: the dark background plus text and the lit keys give many distinct colours.
        let distinct: std::collections::HashSet<[u8; 4]> = image.pixels().map(|pixel| pixel.0).collect();
        assert!(distinct.len() > 50, "only {} colours in the rendered window", distinct.len());
    }
}
