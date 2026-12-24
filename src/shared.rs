//! State and messages shared between the MIDI thread, the audio thread and the UI.
//!
//! Notes travel from the MIDI callback (or a mouse click) to the audio callback through a lock-free
//! queue. The UI only *reads* what happened; it is never in the path between a key press and sound.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The on-screen keyboard spans C2 to C7 (middle C is C4 = MIDI note 60).
pub const LOWEST_NOTE: u8 = 36;
pub const HIGHEST_NOTE: u8 = 96;

const EVENT_QUEUE_CAPACITY: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    NoteOn { note: u8, velocity: u8 },
    NoteOff { note: u8 },
    Sustain(bool),
    AllNotesOff,
}

/// A message stamped with the moment it was created, so the audio thread can measure how long it
/// waited in the queue.
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub msg: Msg,
    pub at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Waveform {
    Sine,
    Triangle,
    Saw,
    Square,
    EPiano,
}

impl Waveform {
    pub const ALL: [Waveform; 5] =
        [Waveform::Sine, Waveform::Triangle, Waveform::Saw, Waveform::Square, Waveform::EPiano];

    pub fn name(self) -> &'static str {
        match self {
            Waveform::Sine => "Sine",
            Waveform::Triangle => "Triangle",
            Waveform::Saw => "Saw",
            Waveform::Square => "Square",
            Waveform::EPiano => "E-Piano (FM)",
        }
    }

    pub fn from_u8(value: u8) -> Waveform {
        Waveform::ALL.get(usize::from(value)).copied().unwrap_or(Waveform::Sine)
    }
}

/// Time between an event being created and the audio thread picking it up.
#[derive(Default)]
pub struct LatencyStats {
    last_us: AtomicU64,
    max_us: AtomicU64,
    sum_us: AtomicU64,
    count: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LatencySnapshot {
    pub last_us: u64,
    pub avg_us: u64,
    pub max_us: u64,
    pub count: u64,
}

impl LatencyStats {
    pub fn record(&self, micros: u64) {
        self.last_us.store(micros, Relaxed);
        self.max_us.fetch_max(micros, Relaxed);
        self.sum_us.fetch_add(micros, Relaxed);
        self.count.fetch_add(1, Relaxed);
    }

    pub fn snapshot(&self) -> LatencySnapshot {
        let count = self.count.load(Relaxed);
        let sum = self.sum_us.load(Relaxed);
        LatencySnapshot {
            last_us: self.last_us.load(Relaxed),
            avg_us: sum.checked_div(count).unwrap_or(0),
            max_us: self.max_us.load(Relaxed),
            count,
        }
    }

    pub fn reset(&self) {
        self.last_us.store(0, Relaxed);
        self.max_us.store(0, Relaxed);
        self.sum_us.store(0, Relaxed);
        self.count.store(0, Relaxed);
    }
}

/// What the audio device was opened with. Written once, by the thread that starts the stream.
#[derive(Clone, Debug, Default)]
pub struct AudioInfo {
    pub device: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: String,
    /// Smallest and largest buffer the device accepts, in frames, if it says.
    pub buffer_range: Option<(u32, u32)>,
    /// What we asked for. `None` means the device default was used.
    pub requested_frames: Option<u32>,
    pub error: Option<String>,
}

pub struct Shared {
    keys: [AtomicU8; 128],
    sustain: AtomicBool,
    waveform: AtomicU8,
    volume_bits: AtomicU32,
    pub latency: LatencyStats,
    /// Size of the most recent audio callback, in frames. This is the buffer actually in use.
    pub callback_frames: AtomicU32,
    /// How many synth voices are sounding right now.
    pub active_voices: AtomicU32,
    /// The delay the audio API predicts between writing a sample and the device playing it.
    pub output_delay_us: AtomicU64,
    pub dropped_events: AtomicU64,
    pub audio: Mutex<AudioInfo>,
    pub midi_inputs: Mutex<Vec<String>>,
    pub midi_connected: Mutex<Vec<String>>,
    pub midi_status: Mutex<String>,
    pub last_midi: Mutex<String>,
}

impl Shared {
    pub fn new() -> Arc<Shared> {
        Arc::new(Shared {
            keys: std::array::from_fn(|_| AtomicU8::new(0)),
            sustain: AtomicBool::new(false),
            waveform: AtomicU8::new(Waveform::EPiano as u8),
            volume_bits: AtomicU32::new(0.6_f32.to_bits()),
            latency: LatencyStats::default(),
            callback_frames: AtomicU32::new(0),
            active_voices: AtomicU32::new(0),
            output_delay_us: AtomicU64::new(0),
            dropped_events: AtomicU64::new(0),
            audio: Mutex::new(AudioInfo::default()),
            midi_inputs: Mutex::new(Vec::new()),
            midi_connected: Mutex::new(Vec::new()),
            midi_status: Mutex::new(String::from("Starting MIDI...")),
            last_midi: Mutex::new(String::new()),
        })
    }

    /// Velocity of a key that is currently down, or 0.
    pub fn key_velocity(&self, note: u8) -> u8 {
        self.keys.get(usize::from(note)).map_or(0, |key| key.load(Relaxed))
    }

    pub fn sustain_down(&self) -> bool {
        self.sustain.load(Relaxed)
    }

    pub fn waveform(&self) -> Waveform {
        Waveform::from_u8(self.waveform.load(Relaxed))
    }

    pub fn set_waveform(&self, waveform: Waveform) {
        self.waveform.store(waveform as u8, Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume_bits.store(volume.clamp(0.0, 1.0).to_bits(), Relaxed);
    }

    /// Mirrors a message into the key state the keyboard drawing reads.
    fn show(&self, msg: Msg) {
        match msg {
            Msg::NoteOn { note, velocity } => {
                if let Some(key) = self.keys.get(usize::from(note)) {
                    key.store(velocity.max(1), Relaxed);
                }
            }
            Msg::NoteOff { note } => {
                if let Some(key) = self.keys.get(usize::from(note)) {
                    key.store(0, Relaxed);
                }
            }
            Msg::Sustain(down) => self.sustain.store(down, Relaxed),
            Msg::AllNotesOff => {
                for key in &self.keys {
                    key.store(0, Relaxed);
                }
            }
        }
    }
}

/// The sending end of one queue into the audio thread. Each sender owns its queue (the queue is
/// single-producer), so the UI and the MIDI thread each get their own.
pub struct EventSender {
    producer: rtrb::Producer<Event>,
    shared: Arc<Shared>,
}

impl EventSender {
    pub fn send(&mut self, msg: Msg) {
        let event = Event { msg, at: Instant::now() };
        self.shared.show(msg);
        if self.producer.push(event).is_err() {
            self.shared.dropped_events.fetch_add(1, Relaxed);
        }
    }
}

/// Creates a queue: the sender goes to a producer thread, the receiver to the audio callback.
pub fn event_queue(shared: &Arc<Shared>) -> (EventSender, rtrb::Consumer<Event>) {
    let (producer, consumer) = rtrb::RingBuffer::new(EVENT_QUEUE_CAPACITY);
    (EventSender { producer, shared: Arc::clone(shared) }, consumer)
}

pub fn note_name(note: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let octave = i32::from(note / 12) - 1;
    format!("{}{}", NAMES[usize::from(note % 12)], octave)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_names_follow_the_korg_convention() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(36), "C2");
        assert_eq!(note_name(69), "A4");
        assert_eq!(note_name(61), "C#4");
    }

    #[test]
    fn sending_updates_the_key_state_and_queues_the_event() {
        let shared = Shared::new();
        let (mut sender, mut consumer) = event_queue(&shared);

        sender.send(Msg::NoteOn { note: 60, velocity: 90 });
        assert_eq!(shared.key_velocity(60), 90);
        assert_eq!(consumer.pop().unwrap().msg, Msg::NoteOn { note: 60, velocity: 90 });

        sender.send(Msg::NoteOff { note: 60 });
        assert_eq!(shared.key_velocity(60), 0);
    }

    #[test]
    fn a_full_queue_drops_events_and_counts_them() {
        let shared = Shared::new();
        let (mut sender, _consumer) = event_queue(&shared);
        for _ in 0..(EVENT_QUEUE_CAPACITY + 10) {
            sender.send(Msg::Sustain(true));
        }
        assert_eq!(shared.dropped_events.load(Relaxed), 10);
    }

    #[test]
    fn latency_stats_track_last_average_and_max() {
        let stats = LatencyStats::default();
        stats.record(100);
        stats.record(300);
        let snapshot = stats.snapshot();
        assert_eq!((snapshot.last_us, snapshot.avg_us, snapshot.max_us, snapshot.count), (300, 200, 300, 2));
        stats.reset();
        assert_eq!(stats.snapshot().count, 0);
    }
}
