# Style Player: MIDI keyboard and latency test (Rust)

This branch is a small Rust prototype with no C++. It does three things:

1. **Draws a piano keyboard** (61 keys, C2 to C7).
2. **Detects a USB MIDI keyboard**, including one plugged in after the app started.
3. **Plays it through a built-in synth** (five voices, 16-note polyphony) and **measures the delay**
   between pressing a key and the sound being produced.

The earlier C++/JUCE skeleton is on `main`.

## Run it

```sh
cargo run --release
```

Use `--release`. A debug build is slower and can make the latency look worse than it is.

The window shows, left to right:

* **MIDI keyboard:** every MIDI input found (a green dot means connected), the last message received
  and the sustain pedal state. Plug a keyboard in or out and the list updates within a second.
* **Sound:** the audio output, the voice (sine, triangle, saw, square or FM e-piano), the volume, and the
  number of voices sounding.
* **Latency:** the audio buffer actually in use, the delay the audio driver reports, how long each MIDI
  note waited before the audio thread picked it up, and an estimate of the total.

The keyboard lights up for notes from your MIDI keyboard and can also be played with the mouse (click
lower on a key for a louder note).

## What the latency numbers mean

Pressing a key travels: keyboard, USB, CoreMIDI, **our MIDI callback**, a lock-free queue, **the audio
callback**, the audio buffer, the driver, the speaker. The window measures the middle part:

* *MIDI to audio thread* is the time from the MIDI callback to the start of the audio block that plays
  the note. It is never longer than one buffer.
* *Driver-reported output delay* is what Core Audio says lies between writing a sample and playing it.
* *Estimated key to speaker* adds the two. USB and the speaker itself add a millisecond or two more.

The window itself is not in the path: a key press goes from the MIDI thread straight to the audio
thread, and the UI only displays what happened.

The app asks for a 128-frame buffer (2.7 ms at 48 kHz), and the Mac's speakers accept it. If the window
shows a bigger buffer than you asked for, the device refused. Some things no software can fix:
**Bluetooth headphones or a Bluetooth MIDI keyboard add roughly 100 to 250 ms.** Use the built-in
speakers or wired headphones, and a USB cable.

## Controls on a MIDI keyboard

* Notes, velocity and the sustain pedal (CC 64) are played. "All notes off" (CC 123) works.
* Drum pads on MIDI channel 10 (the usual default for the pads on controllers such as the MPK Mini) are
  shown in "Last message" but not played as pitched notes.
* Octave shifts on the keyboard work, though the drawn keyboard only shows C2 to C7.

## Checking without a keyboard

```sh
cargo run --release -- --info             # lists the audio output and the MIDI inputs
cargo run --release -- --selftest         # plays one quiet beep and prints the measured latency
cargo run --release -- --selftest-midi    # creates a virtual MIDI keyboard, detects it, plays a note
cargo run --release -- --quit-after=3000  # opens the window and closes it again after 3 seconds
```

`--selftest-midi` needs virtual MIDI ports, so it works on macOS and Linux but not Windows.

## Development

```sh
cargo test                  # 19 tests, including a headless render of the window to target/snapshots/window.png
cargo clippy --all-targets
cargo fmt
```

VS Code: install the recommended extensions (rust-analyzer, CodeLLDB), then use *Terminal > Run Task*.
`.github/workflows/ci.yml` formats, lints and tests on macOS and Windows; it has never run (there is no
GitHub remote), and **the Windows build has not been tried.**

| File | What it does |
|---|---|
| `src/main.rs` | Starts audio, MIDI and the window; the command-line options |
| `src/shared.rs` | The note queue, shared state and latency statistics |
| `src/midi.rs` | Finds MIDI keyboards (`midir`) and turns their bytes into notes |
| `src/audio.rs` | The audio output (`cpal`) and the real-time callback |
| `src/synth.rs` | The synthesiser: voices, envelopes, waveforms, sustain pedal |
| `src/keyboard.rs` | Draws the keyboard and handles mouse playing |
| `src/app.rs` | The window (`egui`) |
| `src/selftest.rs` | The `--info` and `--selftest` checks |

The audio callback never allocates, locks or does I/O.

## Content

No Korg factory content, and nothing from Arrangium, belongs in this repository. Keep your own Korg files
under `fixtures/local/`, which is git-ignored.
