#![allow(dead_code)]

use seqbeat_engine::{Clip, Cmd, Controller, DeviceKind, Engine, Note, STEP_TICKS, create};

pub const SR: f32 = 48_000.0;
/// At 120 BPM a 16th step lasts 6000 samples at 48 kHz.
pub const SPS: usize = 6000;

pub fn setup() -> (Engine, Controller) {
    let (e, mut c) = create(SR);
    c.send(Cmd::SetBpm(120.0));
    (e, c)
}

pub const KICK: u8 = 36;

pub fn with_box(c: &mut Controller, track: u8) {
    let d = c.device(DeviceKind::DrumSynth);
    assert!(c.send(Cmd::SetInstrument(track, Some(d))));
}

/// A clip `len_steps` sixteenths long with one-step notes at (pitch, step).
pub fn clip_with(hits: &[(u8, u32)], len_steps: u32) -> Box<Clip> {
    let notes: Vec<Note> = hits.iter().map(|&(p, s)| Note::new(s * STEP_TICKS, STEP_TICKS, p, 100)).collect();
    Clip::new(len_steps * STEP_TICKS, &notes)
}

/// Renders `frames` frames in blocks of `block`. The first call on an engine first renders
/// and drops the master limiter's lookahead, so what it returns lines up with the song
/// from its first sample, as it did before the output had a delay.
pub fn render(e: &mut Engine, frames: usize, block: usize) -> Vec<f32> {
    preroll(e);
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(block * 2) {
        e.process(chunk, 2);
    }
    out
}

/// Renders `frames` frames in blocks of `block` with no preroll: for tests about the song
/// and the events an instrument hears, which the output delay does not move.
pub fn render_raw(e: &mut Engine, frames: usize, block: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(block * 2) {
        e.process(chunk, 2);
    }
    out
}

/// On a fresh engine, renders and drops the output delay (see [`render`]).
pub fn preroll(e: &mut Engine) {
    if e.frames_rendered() == 0 {
        let mut skip = vec![0.0; e.latency_frames() * 2];
        e.process(&mut skip, 2);
    }
}

pub fn first_nonzero_frame(buf: &[f32]) -> Option<usize> {
    buf.chunks(2).position(|f| f[0] != 0.0 || f[1] != 0.0)
}
