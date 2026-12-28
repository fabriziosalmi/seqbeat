//! Audio device: opens the default output through cpal (CoreAudio on macOS) and
//! runs the engine in its callback.

use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, StreamConfig, SupportedBufferSize};

use crate::engine::{Controller, create};

pub struct AudioHost {
    pub ctl: Controller,
    pub sample_rate: u32,
    pub channels: u16,
    pub requested_frames: u32,
    _stream: cpal::Stream,
}

impl AudioHost {
    /// Opens the default output device and starts the stream. `buffer_frames` is a
    /// request; the device may clamp it, and the callback reports what it really gets.
    pub fn open(buffer_frames: u32) -> Result<AudioHost, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no default output device")?;
        let def = device.default_output_config().map_err(|e| format!("default output config: {e}"))?;
        let supported = if def.sample_format() == SampleFormat::F32 {
            def
        } else {
            device
                .supported_output_configs()
                .map_err(|e| format!("output configs: {e}"))?
                .filter(|r| r.sample_format() == SampleFormat::F32)
                .map(|r| r.with_max_sample_rate())
                .next()
                .ok_or("device has no f32 output format")?
        };
        let sample_rate = supported.sample_rate();
        let channels = supported.channels();
        let mut config: StreamConfig = supported.config();
        config.buffer_size = match supported.buffer_size() {
            SupportedBufferSize::Range { min, max } => BufferSize::Fixed(buffer_frames.clamp(*min, *max)),
            SupportedBufferSize::Unknown => BufferSize::Default,
        };
        let requested_frames = match config.buffer_size {
            BufferSize::Fixed(n) => n,
            BufferSize::Default => 0,
        };

        let (mut engine, ctl) = create(sample_rate as f32);
        let shared = engine.shared().clone();
        let engine_shared = shared.clone();
        let ch = channels as usize;
        let sr = sample_rate as f32;
        let stream = device
            .build_output_stream(
                config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let t0 = Instant::now();
                    engine.process(data, ch);
                    let frames = (data.len() / ch) as u32;
                    let budget = frames as f32 / sr;
                    shared.report_load(t0.elapsed().as_secs_f32() / budget, frames);
                },
                {
                    let shared = engine_shared.clone();
                    move |e| {
                        // CoreAudio reports a missed deadline of its I/O thread here: a gap
                        // in the output, whatever the engine's own load was.
                        shared.device_errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        eprintln!("seqbeat: audio stream error: {e}");
                    }
                },
                None,
            )
            .map_err(|e| format!("build output stream: {e}"))?;
        stream.play().map_err(|e| format!("start stream: {e}"))?;
        Ok(AudioHost { ctl, sample_rate, channels, requested_frames, _stream: stream })
    }
}
