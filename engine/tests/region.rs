//! Audio clip regions: where a launch starts in the file, where the loop goes back to,
//! one-shot clips that stop their track, and warp markers that the file follows.
//!
//! The sample is a ramp (frame k holds k / 2^17), so the output says which file frame
//! was played. At 120 BPM and 48 kHz one tick lasts 25 output frames.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use common::*;
use seqbeat_engine::{BAR_TICKS, Clip, Cmd, PPQ, Region, STEP_TICKS, Sample};

const FRAMES: usize = 96_000;

fn ramp() -> Arc<Sample> {
    let v: Vec<f32> = (0..FRAMES).map(|k| k as f32 / 131_072.0).collect();
    Sample::new(&v, None)
}

/// The file frame a ramp value stands for.
fn frame_of(x: f32) -> f64 {
    x as f64 * 131_072.0
}

fn play(len: u32, region: Region, frames: usize) -> (Vec<f32>, i32) {
    let (mut e, mut c) = setup();
    let clip = Clip::audio(len, ramp(), 1.0, false).with_region(region);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let out = render(&mut e, frames, 128);
    let left = out.chunks(2).map(|f| f[0]).collect();
    (left, c.shared.tracks[0].playing_slot.load(Relaxed))
}

fn near(got: f32, frame: f64) -> bool {
    (frame_of(got) - frame).abs() < 0.01
}

#[test]
fn a_launch_starts_at_the_region_start() {
    // 960 ticks in = 24000 file frames at the file's own speed.
    let (out, _) = play(BAR_TICKS, Region { start: PPQ, ..Default::default() }, 2000);
    for i in [0, 1, 100, 1999] {
        assert!(near(out[i], 24_000.0 + i as f64), "frame {i}: {}", frame_of(out[i]));
    }
}

#[test]
fn the_loop_goes_back_to_the_loop_start() {
    // Two steps long (12000 frames), looping from the second step (6000).
    let region = Region { start: 0, loop_start: STEP_TICKS, ..Default::default() };
    let (out, slot) = play(2 * STEP_TICKS, region, 30_000);
    for (i, want) in [(100, 100.0), (12_100, 6_100.0), (18_100, 6_100.0), (24_100, 6_100.0)] {
        assert!(near(out[i], want), "frame {i}: {} instead of {want}", frame_of(out[i]));
    }
    assert_eq!(slot, 0);
}

#[test]
fn a_one_shot_clip_plays_once_and_stops_its_track() {
    let region = Region { start: 0, one_shot: true, ..Default::default() };
    let (out, slot) = play(STEP_TICKS, region, 20_000);
    assert!(near(out[100], 100.0));
    // Faded over the last 64 frames, then silent.
    assert!(out[6_000..].iter().all(|&x| x == 0.0), "sound after the end");
    assert!(out[5_999] < out[5_900], "no fade before the end");
    assert_eq!(slot, -1, "the track still plays");
}

#[test]
fn warp_markers_set_the_speed_through_the_file() {
    // The first beat plays at the file's own speed (0.5 s per beat at 120 BPM), the
    // second at half speed; after the last marker the last segment goes on.
    let warp = vec![(0.0, 0.0), (PPQ as f64, 0.5), (2.0 * PPQ as f64, 0.75)];
    let (out, _) = play(BAR_TICKS, Region { warp, ..Default::default() }, 80_000);
    for (i, want) in [(1_000, 1_000.0), (26_000, 25_000.0), (26_001, 25_000.5), (72_000, 48_000.0)] {
        assert!(near(out[i], want), "frame {i}: {} instead of {want}", frame_of(out[i]));
    }
}

#[test]
fn warp_markers_combine_with_the_region_start() {
    // Re-pitched to twice the speed, launched one beat in: file second 1.0.
    let warp = vec![(0.0, 0.0), (PPQ as f64, 1.0)];
    let (out, _) = play(BAR_TICKS, Region { start: PPQ, warp, ..Default::default() }, 2_000);
    assert!(near(out[0], 48_000.0), "{}", frame_of(out[0]));
    assert!(near(out[500], 49_000.0), "{}", frame_of(out[500]));
}

#[test]
fn bad_regions_are_made_safe() {
    let warp = vec![(0.0, 0.0), (10.0, f64::NAN), (5.0, 1.0), (20.0, 2.0), (20.0, 3.0)];
    let c = Clip::audio(STEP_TICKS, ramp(), 1.0, false).with_region(Region { start: 9_999, loop_start: 9_999, one_shot: false, warp });
    assert_eq!(c.region.start, STEP_TICKS - 1);
    assert_eq!(c.region.loop_start, STEP_TICKS - 1);
    assert_eq!(c.region.warp, vec![(0.0, 0.0), (5.0, 1.0), (20.0, 2.0)]);
    let one = Clip::audio(STEP_TICKS, ramp(), 1.0, false).with_region(Region { warp: vec![(0.0, 0.0)], ..Default::default() });
    assert!(one.region.warp.is_empty());
}

#[test]
fn positions_wrap_like_before_without_a_region() {
    let c = Clip::audio(BAR_TICKS, ramp(), 1.0, false);
    let len = BAR_TICKS as f64;
    for t in [0.0, 1.0, len - 1.0, len, len + 7.0, 5.0 * len + 3.0] {
        assert_eq!(c.position(t), Some(t.rem_euclid(len)), "t = {t}");
    }
    assert_eq!(c.position(-1.0), None);
}
