//! Audio output. The callback does no allocation, locking or I/O: it drains two lock-free queues
//! (one fed by the MIDI thread, one by the UI), runs the synth and writes samples.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig,
    SupportedBufferSize,
};

use crate::shared::{AudioInfo, EventSender, Msg, Shared, event_queue};
use crate::synth::Synth;

/// The buffer we ask for. 128 frames is about 2.7 ms at 48 kHz; the device may clamp it.
pub const TARGET_BUFFER_FRAMES: u32 = 128;

/// A running audio output and the two ways of sending it notes.
pub struct AudioOutput {
    /// Keep alive: dropping the stream stops the sound.
    pub stream: Stream,
    /// For the MIDI thread.
    pub midi: EventSender,
    /// For the on-screen keyboard.
    pub ui: EventSender,
}

/// Opens the default output device and starts playing.
pub fn start(shared: &Arc<Shared>) -> Result<AudioOutput, String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("No audio output device found")?;
    let device_name = device
        .description()
        .map(|description| description.name().to_string())
        .unwrap_or_else(|_| String::from("(unnamed device)"));

    let supported = device.default_output_config().map_err(|e| format!("No default output config: {e}"))?;
    let sample_format = supported.sample_format();
    let buffer_range = match supported.buffer_size() {
        SupportedBufferSize::Range { min, max } => Some((*min, *max)),
        _ => None,
    };
    let requested_frames = buffer_range.map(|(min, max)| TARGET_BUFFER_FRAMES.clamp(min, max));

    let mut info = AudioInfo {
        device: device_name,
        sample_rate: supported.sample_rate(),
        channels: supported.channels(),
        sample_format: format!("{sample_format:?}"),
        buffer_range,
        requested_frames,
        error: None,
    };

    let base: StreamConfig = supported.into();
    let mut attempts = Vec::new();
    if let Some(frames) = requested_frames {
        attempts.push((Some(frames), StreamConfig { buffer_size: BufferSize::Fixed(frames), ..base }));
    }
    attempts.push((None, StreamConfig { buffer_size: BufferSize::Default, ..base }));

    let mut last_error = String::new();
    for (requested, config) in attempts {
        // Fresh queues for every attempt: building the stream moves them into the callback.
        let (midi, midi_queue) = event_queue(shared);
        let (ui, ui_queue) = event_queue(shared);

        match build(&device, config, sample_format, shared, midi_queue, ui_queue) {
            Ok(stream) => match stream.play() {
                Ok(()) => {
                    info.requested_frames = requested;
                    *shared.audio.lock().unwrap() = info;
                    return Ok(AudioOutput { stream, midi, ui });
                }
                Err(e) => last_error = format!("Could not start the stream: {e}"),
            },
            Err(e) => last_error = e,
        }
    }

    info.requested_frames = None;
    info.error = Some(last_error.clone());
    *shared.audio.lock().unwrap() = info;
    Err(last_error)
}

fn build(
    device: &Device,
    config: StreamConfig,
    format: SampleFormat,
    shared: &Arc<Shared>,
    midi: rtrb::Consumer<crate::shared::Event>,
    ui: rtrb::Consumer<crate::shared::Event>,
) -> Result<Stream, String> {
    match format {
        SampleFormat::F32 => build_typed::<f32>(device, config, shared, midi, ui),
        SampleFormat::I16 => build_typed::<i16>(device, config, shared, midi, ui),
        SampleFormat::I32 => build_typed::<i32>(device, config, shared, midi, ui),
        SampleFormat::U16 => build_typed::<u16>(device, config, shared, midi, ui),
        other => Err(format!("Unsupported sample format {other:?}")),
    }
}

fn build_typed<T>(
    device: &Device,
    config: StreamConfig,
    shared: &Arc<Shared>,
    mut midi_queue: rtrb::Consumer<crate::shared::Event>,
    mut ui_queue: rtrb::Consumer<crate::shared::Event>,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let mut synth = Synth::new(config.sample_rate as f32, shared.volume());
    let callback_shared = Arc::clone(shared);
    let error_shared = Arc::clone(shared);

    device
        .build_output_stream(
            config,
            move |data: &mut [T], info: &OutputCallbackInfo| {
                let shared = &callback_shared;
                let wave = shared.waveform();

                for queue in [&mut midi_queue, &mut ui_queue] {
                    while let Ok(event) = queue.pop() {
                        if matches!(event.msg, Msg::NoteOn { .. }) {
                            shared.latency.record(event.at.elapsed().as_micros() as u64);
                        }
                        synth.handle(event.msg, wave);
                    }
                }

                let timestamp = info.timestamp();
                let delay = timestamp.playback.saturating_duration_since(timestamp.callback);
                shared.output_delay_us.store(delay.as_micros() as u64, Relaxed);
                shared.callback_frames.store((data.len() / channels) as u32, Relaxed);
                shared.active_voices.store(synth.active_voices() as u32, Relaxed);

                let volume = shared.volume();
                for frame in data.chunks_mut(channels) {
                    let sample = T::from_sample(synth.next_sample(volume));
                    for out in frame {
                        *out = sample;
                    }
                }
            },
            move |error| {
                if let Ok(mut info) = error_shared.audio.lock() {
                    info.error = Some(error.to_string());
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}
