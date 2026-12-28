//! What Complex mode costs on the audio thread (run with --ignored, release).

mod common;

use std::time::Instant;

use common::*;
use seqbeat_engine::{BAR_TICKS, Clip, Cmd, MAX_TRACKS, PPQ, Region, Sample, StreamSource};

/// Average cost per frame per clip, load of `MAX_TRACKS` clips, and the slowest
/// callback of 512 frames against its period.
fn cost(label: &str, setup_clip: impl Fn(u8) -> Box<Clip>) {
    let (mut e, mut c) = setup();
    for t in 0..MAX_TRACKS as u8 {
        c.send(Cmd::SetClip { track: t, slot: 0, clip: setup_clip(t) });
        c.send(Cmd::Launch { track: t, slot: 0 });
    }
    let mut buf = vec![0.0f32; 1024];
    for _ in 0..200 {
        e.process(&mut buf, 2);
    }
    let blocks = 2_000;
    let mut worst = 0.0f64;
    let t0 = Instant::now();
    for _ in 0..blocks {
        let t = Instant::now();
        e.process(&mut buf, 2);
        worst = worst.max(t.elapsed().as_secs_f64());
    }
    let dt = t0.elapsed().as_secs_f64();
    let frames = blocks as f64 * 512.0;
    let ns = dt / frames / MAX_TRACKS as f64 * 1e9;
    let load = dt / (frames / SR as f64) * 100.0;
    let peak = worst / (512.0 / SR as f64) * 100.0;
    println!("{label}: {ns:.1} ns per frame per clip, {MAX_TRACKS} clips use {load:.1}% of one core, slowest 512-frame callback {peak:.1}% of its period");
}

#[test]
#[ignore]
fn cost_of_complex_mode() {
    let s: Vec<f32> = (0..(20.0 * SR) as usize).map(|k| ((k * 7919) % 2000) as f32 / 4000.0 - 0.25).collect();
    let sample = Sample::new(&s, Some(&s));
    let warp = |speed: f64| Region { start: 0, loop_start: 0, one_shot: false, warp: vec![(0.0, 0.0), (PPQ as f64, 0.5 * speed)] };
    let attacks: Vec<f64> = (0..80).map(|k| k as f64 * 0.25).collect();
    cost("re-pitched, 1.27x", |_| Clip::audio(BAR_TICKS * 8, sample.clone(), 0.1, false).with_region(warp(1.27)));
    for speed in [0.94, 1.27, 1.66] {
        cost(&format!("stretched, resident, {speed}x"), |_| {
            Clip::audio(BAR_TICKS * 8, sample.clone(), 0.1, false).with_region(warp(speed)).with_stretch(&attacks)
        });
    }
    let src = StreamSource::new(s.len() as u64, 44_100.0, 0, &s, Some(&s), true);
    cost("stretched, 44.1 kHz streamed (head), 1.27x", |_| {
        Clip::streamed(BAR_TICKS * 8, src.clone(), 0.1, false).with_region(warp(1.27)).with_stretch(&attacks)
    });
}
