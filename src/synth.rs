//! A small polyphonic synthesiser. Everything is preallocated: rendering never allocates, locks or
//! touches the filesystem, so it is safe to run inside the audio callback.

use std::f32::consts::TAU;

use crate::shared::{Msg, Waveform};

pub const MAX_VOICES: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Idle,
    Attack,
    Held,
    Release,
}

#[derive(Clone, Copy)]
struct Voice {
    stage: Stage,
    note: u8,
    /// The key is physically down.
    gate: bool,
    /// The key was released while the sustain pedal was down.
    sustained: bool,
    wave: Waveform,
    phase: f32,
    mod_phase: f32,
    phase_inc: f32,
    level: f32,
    velocity: f32,
    /// Counts note-ons, so the oldest voice can be stolen.
    age: u64,
}

impl Voice {
    const IDLE: Voice = Voice {
        stage: Stage::Idle,
        note: 0,
        gate: false,
        sustained: false,
        wave: Waveform::Sine,
        phase: 0.0,
        mod_phase: 0.0,
        phase_inc: 0.0,
        level: 0.0,
        velocity: 0.0,
        age: 0,
    };
}

pub struct Synth {
    voices: [Voice; MAX_VOICES],
    sample_rate: f32,
    pedal: bool,
    counter: u64,
    smoothed_volume: f32,
    attack_step: f32,
    release_coef: f32,
    epiano_decay_coef: f32,
}

fn polyblep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

fn note_frequency(note: u8) -> f32 {
    440.0 * 2.0_f32.powf((f32::from(note) - 69.0) / 12.0)
}

/// Per-sample multiplier that reaches 1/1000 of the starting level after `seconds`.
fn decay_coefficient(seconds: f32, sample_rate: f32) -> f32 {
    (0.001_f32).powf(1.0 / (seconds * sample_rate))
}

impl Synth {
    pub fn new(sample_rate: f32, initial_volume: f32) -> Synth {
        Synth {
            voices: [Voice::IDLE; MAX_VOICES],
            sample_rate,
            pedal: false,
            counter: 0,
            smoothed_volume: initial_volume,
            attack_step: 1.0 / (0.003 * sample_rate),
            release_coef: decay_coefficient(0.25, sample_rate),
            epiano_decay_coef: decay_coefficient(2.5, sample_rate),
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|voice| voice.stage != Stage::Idle).count()
    }

    pub fn handle(&mut self, msg: Msg, wave: Waveform) {
        match msg {
            Msg::NoteOn { note, velocity } => self.note_on(note, velocity, wave),
            Msg::NoteOff { note } => self.note_off(note),
            Msg::Sustain(down) => self.set_pedal(down),
            Msg::AllNotesOff => {
                self.pedal = false;
                for voice in &mut self.voices {
                    if voice.stage != Stage::Idle {
                        voice.gate = false;
                        voice.sustained = false;
                        voice.stage = Stage::Release;
                    }
                }
            }
        }
    }

    fn note_on(&mut self, note: u8, velocity: u8, wave: Waveform) {
        self.counter += 1;
        let index = self.free_or_stolen_voice();
        let voice = &mut self.voices[index];
        *voice = Voice {
            stage: Stage::Attack,
            note,
            gate: true,
            sustained: false,
            wave,
            phase: 0.0,
            mod_phase: 0.0,
            phase_inc: note_frequency(note) / self.sample_rate,
            level: 0.0,
            velocity: (f32::from(velocity) / 127.0).powf(1.4),
            age: self.counter,
        };
    }

    fn free_or_stolen_voice(&self) -> usize {
        if let Some(index) = self.voices.iter().position(|voice| voice.stage == Stage::Idle) {
            return index;
        }
        // Prefer the quietest voice that is already fading out, otherwise the oldest one.
        let releasing = self
            .voices
            .iter()
            .enumerate()
            .filter(|(_, voice)| voice.stage == Stage::Release)
            .min_by(|(_, a), (_, b)| a.level.total_cmp(&b.level));
        if let Some((index, _)) = releasing {
            return index;
        }
        self.voices.iter().enumerate().min_by_key(|(_, voice)| voice.age).map_or(0, |(index, _)| index)
    }

    fn note_off(&mut self, note: u8) {
        for voice in &mut self.voices {
            if voice.stage != Stage::Idle && voice.gate && voice.note == note {
                voice.gate = false;
                if self.pedal {
                    voice.sustained = true;
                } else {
                    voice.stage = Stage::Release;
                }
            }
        }
    }

    fn set_pedal(&mut self, down: bool) {
        self.pedal = down;
        if !down {
            for voice in &mut self.voices {
                if voice.sustained && !voice.gate {
                    voice.sustained = false;
                    voice.stage = Stage::Release;
                }
            }
        }
    }

    /// Renders one mono sample. `volume` is the master volume (0..1).
    pub fn next_sample(&mut self, volume: f32) -> f32 {
        // Smooth volume changes so dragging the slider does not click.
        self.smoothed_volume += (volume - self.smoothed_volume) * 0.002;

        let mut mix = 0.0;
        for voice in &mut self.voices {
            if voice.stage == Stage::Idle {
                continue;
            }

            match voice.stage {
                Stage::Attack => {
                    voice.level += self.attack_step;
                    if voice.level >= 1.0 {
                        voice.level = 1.0;
                        voice.stage = Stage::Held;
                    }
                }
                Stage::Held => {
                    if voice.wave == Waveform::EPiano {
                        voice.level *= self.epiano_decay_coef;
                    }
                }
                Stage::Release => {
                    voice.level *= self.release_coef;
                    if voice.level < 1.0e-4 {
                        voice.stage = Stage::Idle;
                        continue;
                    }
                }
                Stage::Idle => continue,
            }

            let dt = voice.phase_inc;
            let raw = match voice.wave {
                Waveform::Sine => (voice.phase * TAU).sin(),
                Waveform::Triangle => 4.0 * (voice.phase - 0.5).abs() - 1.0,
                Waveform::Saw => 2.0 * voice.phase - 1.0 - polyblep(voice.phase, dt),
                Waveform::Square => {
                    let naive = if voice.phase < 0.5 { 1.0 } else { -1.0 };
                    naive + polyblep(voice.phase, dt) - polyblep((voice.phase + 0.5) % 1.0, dt)
                }
                Waveform::EPiano => {
                    // Two-operator FM: the modulation fades with the note, like a tine.
                    let index = 0.4 + 2.2 * voice.velocity * voice.level;
                    let modulator = (voice.mod_phase * TAU).sin();
                    voice.mod_phase = (voice.mod_phase + dt) % 1.0;
                    (voice.phase * TAU + index * modulator).sin()
                }
            };

            voice.phase = (voice.phase + dt) % 1.0;
            mix += raw * voice.level * voice.velocity;
        }

        (mix * 0.3 * self.smoothed_volume).tanh()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(synth: &mut Synth, samples: usize) -> Vec<f32> {
        (0..samples).map(|_| synth.next_sample(1.0)).collect()
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0_f32, |max, s| max.max(s.abs()))
    }

    #[test]
    fn silent_until_a_note_is_played() {
        let mut synth = Synth::new(48_000.0, 1.0);
        assert_eq!(peak(&render(&mut synth, 1000)), 0.0);
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn a_note_on_makes_sound_and_the_release_fades_to_silence() {
        let mut synth = Synth::new(48_000.0, 1.0);
        synth.handle(Msg::NoteOn { note: 69, velocity: 100 }, Waveform::Sine);
        assert!(peak(&render(&mut synth, 4800)) > 0.05);
        assert_eq!(synth.active_voices(), 1);

        synth.handle(Msg::NoteOff { note: 69 }, Waveform::Sine);
        render(&mut synth, 48_000 * 3);
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn velocity_changes_loudness() {
        let mut soft = Synth::new(48_000.0, 1.0);
        let mut loud = Synth::new(48_000.0, 1.0);
        soft.handle(Msg::NoteOn { note: 60, velocity: 20 }, Waveform::Sine);
        loud.handle(Msg::NoteOn { note: 60, velocity: 120 }, Waveform::Sine);
        assert!(peak(&render(&mut loud, 4800)) > 2.0 * peak(&render(&mut soft, 4800)));
    }

    #[test]
    fn sustain_pedal_holds_released_notes_until_it_is_lifted() {
        let mut synth = Synth::new(48_000.0, 1.0);
        synth.handle(Msg::Sustain(true), Waveform::Sine);
        synth.handle(Msg::NoteOn { note: 60, velocity: 100 }, Waveform::Sine);
        synth.handle(Msg::NoteOff { note: 60 }, Waveform::Sine);
        render(&mut synth, 48_000 * 2);
        assert_eq!(synth.active_voices(), 1, "still sounding with the pedal down");

        synth.handle(Msg::Sustain(false), Waveform::Sine);
        render(&mut synth, 48_000 * 3);
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn playing_more_notes_than_voices_steals_instead_of_failing() {
        let mut synth = Synth::new(48_000.0, 1.0);
        for note in 40..(40 + MAX_VOICES as u8 + 4) {
            synth.handle(Msg::NoteOn { note, velocity: 90 }, Waveform::Saw);
            render(&mut synth, 16);
        }
        assert_eq!(synth.active_voices(), MAX_VOICES);
    }

    #[test]
    fn all_notes_off_silences_everything() {
        let mut synth = Synth::new(48_000.0, 1.0);
        for note in [60, 64, 67] {
            synth.handle(Msg::NoteOn { note, velocity: 90 }, Waveform::Square);
        }
        synth.handle(Msg::AllNotesOff, Waveform::Square);
        render(&mut synth, 48_000 * 3);
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn every_waveform_stays_within_range() {
        for wave in Waveform::ALL {
            let mut synth = Synth::new(44_100.0, 1.0);
            for note in [36, 60, 96] {
                synth.handle(Msg::NoteOn { note, velocity: 127 }, wave);
            }
            let samples = render(&mut synth, 20_000);
            assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0), "{wave:?}");
            assert!(peak(&samples) > 0.01, "{wave:?} is silent");
        }
    }
}
