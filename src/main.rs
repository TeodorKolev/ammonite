//! Style Player: a MIDI keyboard and latency test.
//!
//! Options (all optional):
//!   --info             print the audio output and the MIDI inputs, then exit
//!   --selftest         play a short quiet beep and print the measured latency, then exit
//!   --selftest-midi    create a virtual MIDI keyboard, play a note through it, then exit
//!   --quit-after=<ms>  open the window and close it again after the delay

mod app;
mod audio;
mod keyboard;
mod midi;
mod selftest;
mod shared;
mod synth;

use std::sync::Arc;
use std::time::Duration;

use eframe::egui;

use crate::shared::{Shared, event_queue};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);

    if has("--info") {
        selftest::info();
        return Ok(());
    }
    if has("--selftest") || has("--selftest-midi") {
        let ok = if has("--selftest-midi") { selftest::midi() } else { selftest::audio() };
        std::process::exit(if ok { 0 } else { 1 });
    }

    let quit_after = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--quit-after="))
        .and_then(|ms| ms.parse::<u64>().ok())
        .map(Duration::from_millis);

    let shared: Arc<Shared> = Shared::new();
    let (stream, ui_sender, midi_sender) = match audio::start(&shared) {
        Ok(output) => (Some(output.stream), Some(output.ui), output.midi),
        Err(error) => {
            eprintln!("Audio unavailable: {error}");
            // MIDI is still shown; its notes just go nowhere.
            let (sender, _unused_consumer) = event_queue(&shared);
            (None, None, sender)
        }
    };
    midi::spawn(Arc::clone(&shared), midi_sender);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 620.0])
            .with_min_inner_size([900.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Style Player - MIDI latency test",
        options,
        Box::new(move |creation| {
            creation.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(app::App::new(shared, stream, ui_sender, quit_after)))
        }),
    )
}
