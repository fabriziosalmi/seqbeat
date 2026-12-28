//! What reading between frames costs on the audio thread (run with --ignored, release).

mod common;

use std::time::Instant;

use common::*;
use seqbeat_engine::{BAR_TICKS, Clip, Cmd, MAX_TRACKS, PPQ, Region, Sample, StreamSource};

fn cost(label: &str, setup_clip: impl Fn(u8) -> Box<Clip>) {
    let (mut e, mut c) = setup();
    for t in 0..MAX_TRACKS as u8 {
        c.send(Cmd::SetClip { track: t, slot: 0, clip: setup_clip(t) });
        c.send(Cmd::Launch { track: t, slot: 0 });
    }
    let mut buf = vec![0.0f32; 512];
    for _ in 0..200 {
        e.process(&mut buf, 2);
    }
    let blocks = 4_000;
    let t0 = Instant::now();
    for _ in 0..blocks {
        e.process(&mut buf, 2);
    }
    let dt = t0.elapsed().as_secs_f64();
    let frames = blocks as f64 * 256.0;
    let ns = dt / frames / MAX_TRACKS as f64 * 1e9;
    let load = dt / (frames / SR as f64) * 100.0;
    println!("{label}: {ns:.1} ns per frame per clip, {MAX_TRACKS} clips use {load:.1}% of one core in real time");
}

#[test]
#[ignore]
fn cost_of_reading_between_frames() {
    let s: Vec<f32> = (0..(8.0 * SR) as usize).map(|k| ((k * 7919) % 2000) as f32 / 4000.0 - 0.25).collect();
    let sample = Sample::new(&s, Some(&s));
    cost("resident, own speed", |_| Clip::audio(BAR_TICKS, sample.clone(), 0.1, false));
    let warp = |speed: f64| Region { start: 0, loop_start: 0, one_shot: false, warp: vec![(0.0, 0.0), (PPQ as f64, 0.5 * speed)] };
    cost("resident, 1.06x", |_| Clip::audio(BAR_TICKS, sample.clone(), 0.1, false).with_region(warp(1.06)));
    cost("resident, 1.5x", |_| Clip::audio(BAR_TICKS, sample.clone(), 0.1, false).with_region(warp(1.5)));
    let src = StreamSource::new(s.len() as u64, 44_100.0, 0, &s, Some(&s), true);
    cost("44.1 kHz streamed (head)", |_| Clip::streamed(BAR_TICKS, src.clone(), 0.1, false));
}
