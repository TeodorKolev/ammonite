//! Command-line checks that need no window: `--info`, `--selftest` and `--selftest-midi`.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::shared::{Msg, Shared};
use crate::{audio, midi};

/// Prints the audio output and the MIDI inputs this machine offers.
pub fn info() {
    println!("Audio output:");
    let shared = Shared::new();
    match audio::start(&shared) {
        Ok(_) => {
            let info = shared.audio.lock().unwrap().clone();
            println!("  device:        {}", info.device);
            println!(
                "  format:        {} Hz, {} channels, {}",
                info.sample_rate, info.channels, info.sample_format
            );
            println!("  buffer range:  {:?} frames", info.buffer_range);
            println!("  we asked for:  {:?} frames", info.requested_frames);
        }
        Err(error) => println!("  unavailable: {error}"),
    }
    println!("MIDI inputs:");
    match midir::MidiInput::new("style-player-info") {
        Ok(input) => {
            let ports = input.ports();
            if ports.is_empty() {
                println!("  (none)");
            }
            for port in &ports {
                println!("  {}", input.port_name(port).unwrap_or_else(|_| String::from("(unnamed)")));
            }
        }
        Err(error) => println!("  unavailable: {error}"),
    }
}

fn report_latency(shared: &Shared) {
    let wait = shared.latency.snapshot();
    println!("callback size:       {} frames", shared.callback_frames.load(Relaxed));
    println!("driver output delay: {:.2} ms", shared.output_delay_us.load(Relaxed) as f64 / 1000.0);
    println!("queue wait:          last {:.2} ms, {} note(s)", wait.last_us as f64 / 1000.0, wait.count);
}

/// Plays one quiet note through the audio path (no MIDI involved). Returns true on success.
pub fn audio() -> bool {
    let shared = Shared::new();
    shared.set_volume(0.25);
    let mut output = match audio::start(&shared) {
        Ok(output) => output,
        Err(error) => {
            eprintln!("audio failed: {error}");
            return false;
        }
    };

    sleep(Duration::from_millis(200));
    output.ui.send(Msg::NoteOn { note: 69, velocity: 80 });
    sleep(Duration::from_millis(400));
    output.ui.send(Msg::NoteOff { note: 69 });
    sleep(Duration::from_millis(300));

    report_latency(&shared);
    shared.callback_frames.load(Relaxed) > 0 && shared.latency.snapshot().count == 1
}

/// Creates a virtual MIDI keyboard, waits for the scanner to find it, plays a note through it and
/// checks that the note reached the audio thread. Returns true on success.
#[cfg(unix)]
pub fn midi() -> bool {
    use midir::MidiOutput;
    use midir::os::unix::VirtualOutput;

    let shared = Shared::new();
    shared.set_volume(0.25);
    let output = match audio::start(&shared) {
        Ok(output) => output,
        Err(error) => {
            eprintln!("audio failed: {error}");
            return false;
        }
    };
    midi::spawn(Arc::clone(&shared), output.midi);

    let mut keyboard =
        match MidiOutput::new("style-player-selftest").map(|out| out.create_virtual("Test Keyboard")) {
            Ok(Ok(connection)) => connection,
            Ok(Err(error)) => {
                eprintln!("could not create a virtual MIDI keyboard: {error}");
                return false;
            }
            Err(error) => {
                eprintln!("MIDI unavailable: {error}");
                return false;
            }
        };

    let started = Instant::now();
    let detected = loop {
        if shared.midi_connected.lock().unwrap().iter().any(|name| name.contains("Test Keyboard")) {
            break true;
        }
        if started.elapsed() > Duration::from_secs(5) {
            break false;
        }
        sleep(Duration::from_millis(50));
    };
    println!("keyboard detected:   {detected} (after {:.1} s)", started.elapsed().as_secs_f64());
    if !detected {
        return false;
    }

    let _ = keyboard.send(&[0x90, 69, 90]); // note on A4
    sleep(Duration::from_millis(400));
    let _ = keyboard.send(&[0x80, 69, 0]); // note off
    sleep(Duration::from_millis(300));

    println!("last MIDI message:   {}", shared.last_midi.lock().unwrap());
    report_latency(&shared);
    shared.latency.snapshot().count == 1
}

#[cfg(not(unix))]
pub fn midi() -> bool {
    eprintln!("--selftest-midi needs virtual MIDI ports, which this platform does not offer.");
    false
}
