//! Beats mode: a clip cut into slices, each played at the file's own speed from its own
//! start, so the beats land on the clip's tempo while each keeps its attack and pitch.
//! When the clip is slower than its file, a slice runs out before the next one starts:
//! it then stays silent, loops its second half, or plays it backwards and forwards.

mod common;

use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use common::*;
use seqbeat_engine::{BAR_TICKS, Clip, Cmd, PPQ, Region, Request, SLICE_FADE, Sample, SliceLoop, Slices, StreamSource};

const RATE: f64 = 48_000.0;
/// The slice starts this long before the attack, so the crossfade is over when it comes.
const PRE: f64 = SLICE_FADE / RATE;

/// A file whose beat `k` (every `beat` seconds) is a tone of `freq(k)` Hz, `dur` seconds
/// long, starting at `k * beat`.
fn beats_file(beat: f64, n: usize, dur: f64, freq: impl Fn(usize) -> f64) -> Vec<f32> {
    let frames = ((n as f64 * beat + 1.0) * RATE) as usize;
    let mut v = vec![0.0f32; frames];
    for k in 0..n {
        let a = (k as f64 * beat * RATE) as usize;
        for j in 0..(dur * RATE) as usize {
            v[a + j] = (0.25 * (TAU * freq(k) * j as f64 / RATE).sin()) as f32;
        }
    }
    v
}

/// Warp markers putting file beat `k` (at `k * beat` s) on clip beat `k`.
fn warp(beat: f64) -> Region {
    Region { start: 0, loop_start: 0, one_shot: false, warp: vec![(0.0, 0.0), (PPQ as f64, beat)] }
}

/// One slice per beat, starting [`PRE`] before it in the output (a clip beat lasts
/// 0.5 s at 120 BPM), so the slice's audio reaches the attack right on the beat.
fn slices(beat: f64, n: usize, looping: SliceLoop) -> Slices {
    let tick_pre = PRE / 0.5 * PPQ as f64;
    let mut at = vec![(0.0, 0.0)];
    at.extend((1..n).map(|k| (k as f64 * PPQ as f64 - tick_pre, k as f64 * beat - PRE)));
    Slices { at, looping }
}

/// Left channel of `secs` seconds of `clip` launched at 0, at 120 BPM (a beat is 0.5 s).
fn play(clip: Box<Clip>, secs: f64) -> Vec<f64> {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, (secs * SR as f64) as usize, 256).chunks(2).map(|f| f[0] as f64).collect()
}

/// Error dB of `y` against the best sine at `freq` (relative to that sine's level).
fn tone_error(y: &[f64], freq: f64) -> f64 {
    let w = TAU * freq / SR as f64;
    let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &x) in y.iter().enumerate() {
        let (s, c) = ((w * i as f64).sin(), (w * i as f64).cos());
        ss += s * s;
        sc += s * c;
        cc += c * c;
        ys += x * s;
        yc += x * c;
    }
    let det = ss * cc - sc * sc;
    let (a, b) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
    let mut err = 0.0;
    for (i, &x) in y.iter().enumerate() {
        let f = a * (w * i as f64).sin() + b * (w * i as f64).cos();
        err += (x - f) * (x - f);
    }
    10.0 * (err / y.len() as f64 / ((a * a + b * b) / 2.0)).log10()
}

fn rms_db(y: &[f64]) -> f64 {
    10.0 * (y.iter().map(|x| x * x).sum::<f64>() / y.len() as f64).log10()
}

fn onset(y: &[f64], from: usize) -> usize {
    from + y[from..].iter().position(|x| x.abs() > 1e-3).expect("no onset")
}

#[test]
fn a_faster_clip_puts_each_beat_on_its_own_beat_at_its_own_pitch() {
    // A 100 BPM file (a beat is 0.6 s) on 120 BPM: 1.2 times faster.
    let n = 8;
    let file = beats_file(0.6, n, 0.2, |_| 1_000.0);
    let s = Sample::new(&file, Some(&file));
    let len = BAR_TICKS * 2;
    let y = play(Clip::audio(len, s.clone(), 1.0, false).with_region(warp(0.6)).with_slices(slices(0.6, n, SliceLoop::Off)), 3.9);
    let beat = (0.5 * SR as f64) as usize;
    let mut worst = 0;
    for k in 0..7 {
        let at = onset(&y, k * beat - k.min(1) * 1_000);
        worst = worst.max(at.abs_diff(k * beat));
        let body = &y[k * beat + 500..k * beat + 9_000];
        let (own, repitched) = (tone_error(body, 1_000.0), tone_error(body, 1_200.0));
        println!("beat {k}: onset at {at} (expected {}), error against 1 kHz {own:.1} dB, against 1.2 kHz {repitched:.1} dB", k * beat);
        assert!(own <= -60.0, "beat {k} is not at its own pitch: {own:.1} dB");
    }
    assert!(worst <= 1, "an onset is {worst} frames off its beat");
    // Without slices the same clip is re-pitched.
    let y = play(Clip::audio(len, s, 1.0, false).with_region(warp(0.6)), 1.0);
    let rp = tone_error(&y[beat + 500..beat + 7_500], 1_200.0);
    println!("without slices: error against 1.2 kHz {rp:.1} dB");
    assert!(rp <= -60.0);
}

/// A 150 BPM file (a beat is 0.4 s, all tone) on 120 BPM: each slice has 0.4 s of audio
/// for 0.5 s of clip. Returns the left channel and the frequency of beat `k`.
fn slower(looping: SliceLoop) -> (Vec<f64>, impl Fn(usize) -> f64) {
    let n = 8;
    // Half a cycle more than a whole number of cycles in 0.2 s, the second half of a
    // slice: the forward loop jumps back onto the opposite phase, the worst case.
    let f = |k: usize| 507.5 + 125.0 * k as f64;
    let file = beats_file(0.4, n, 0.4, f);
    let s = Sample::new(&file, Some(&file));
    (play(Clip::audio(BAR_TICKS * 2, s, 1.0, false).with_region(warp(0.4)).with_slices(slices(0.4, n, looping)), 3.9), f)
}

#[test]
fn a_slower_clip_with_the_loop_off_leaves_the_rest_of_each_beat_silent() {
    let (y, _) = slower(SliceLoop::Off);
    let beat = (0.5 * SR as f64) as usize;
    for k in 0..6 {
        // Audio for 0.4 s, then silence until the next beat (less its pre-roll).
        let gap = &y[k * beat + 19_500..(k + 1) * beat - 400];
        let level = rms_db(gap);
        println!("beat {k}: gap at {level:.1} dB");
        assert!(level <= -100.0, "beat {k}: {level:.1} dB in the gap");
    }
}

/// The largest step between two consecutive samples in `y`, against the largest step a
/// sine of `freq` at the same level takes.
fn steps(y: &[f64], freq: f64) -> f64 {
    let peak = y.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    let max_step = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
    max_step / (peak * TAU * freq / SR as f64)
}

fn looped(looping: SliceLoop) {
    let (y, f) = slower(looping);
    let beat = (0.5 * SR as f64) as usize;
    for k in 0..6 {
        let tone = &y[k * beat + 2_000..k * beat + 18_000];
        let gap = &y[k * beat + 19_500..(k + 1) * beat - 400];
        let (lt, lg) = (rms_db(tone), rms_db(gap));
        let err = tone_error(gap, f(k));
        let jump = steps(&y[k * beat + 2_000..(k + 1) * beat - 400], f(k));
        println!("{looping:?} beat {k}: tone {lt:.2} dB, gap {lg:.2} dB, gap against {} Hz {err:.1} dB, largest step {jump:.3}x a sine's", f(k));
        assert!((lt - lg).abs() <= 0.5, "beat {k}: the gap is at {lg:.2} dB, the tone at {lt:.2} dB");
        assert!(err <= -40.0, "beat {k}: the gap is not the beat's tone ({err:.1} dB)");
        assert!(jump <= 1.1, "beat {k}: a step {jump:.3} times a sine's (a click)");
    }
}

#[test]
fn a_slower_clip_looping_forward_fills_each_beat_with_its_own_tone_and_no_click() {
    looped(SliceLoop::Forward);
}

#[test]
fn a_slower_clip_looping_back_and_forth_fills_each_beat_with_its_own_tone_and_no_click() {
    looped(SliceLoop::BackAndForth);
}

#[test]
fn slices_at_the_files_own_tempo_play_the_file_unchanged() {
    let n = 8;
    let file = beats_file(0.5, n, 0.3, |k| 300.0 + 200.0 * k as f64);
    let s = Sample::new(&file, Some(&file));
    let a = play(Clip::audio(BAR_TICKS * 2, s.clone(), 1.0, false).with_region(warp(0.5)), 3.9);
    let b = play(Clip::audio(BAR_TICKS * 2, s, 1.0, false).with_region(warp(0.5)).with_slices(slices(0.5, n, SliceLoop::Forward)), 3.9);
    let err: f64 = a.iter().zip(&b).map(|(x, y)| (x - y) * (x - y)).sum::<f64>() / a.len() as f64;
    let db = 10.0 * (err / (0.25f64 * 0.25 / 2.0)).log10();
    println!("slices at the file's tempo: {db:.1} dB from the file");
    assert!(db <= -120.0, "{db:.1} dB");
}

struct Reader {
    l: Arc<Vec<f32>>,
    pending: Option<(Request, f64)>,
    last_end: Vec<(u32, u64)>,
    now: f64,
}

impl Reader {
    fn step(&mut self, c: &seqbeat_engine::Controller, dt: f64) {
        self.now += dt;
        loop {
            if let Some((req, ready)) = self.pending {
                if ready > self.now {
                    return;
                }
                let (a, b) = (req.start as usize, (req.start + req.frames as u64) as usize);
                c.streamer.write(&req, &self.l[a..b], &self.l[a..b]);
                self.last_end.retain(|&(w, _)| w != req.window);
                self.last_end.push((req.window, req.start + req.frames as u64));
                self.pending = None;
            }
            let Some(req) = c.streamer.next_request() else { return };
            let continues = self.last_end.iter().any(|&(w, e)| w == req.window && e == req.start);
            self.pending = Some((req, self.now + if continues { 0.012 } else { 0.8 }));
        }
    }
}

#[test]
fn a_streamed_beats_clip_plays_exactly_like_memory_with_a_slow_disk() {
    // 40 beats of a 150 BPM file looping forward on 120 BPM, from a file streamed with
    // a head that covers the launch, every seek taking 0.8 s.
    let n = 40;
    let file = beats_file(0.4, n, 0.4, |k| 400.0 + 50.0 * (k % 9) as f64);
    let len = BAR_TICKS * 8;
    let clip = |c: Box<Clip>| c.with_region(warp(0.4)).with_slices(slices(0.4, n, SliceLoop::Forward));
    let secs = 20.0;
    let (mut e1, mut c1) = setup();
    c1.send(Cmd::SetClip { track: 0, slot: 0, clip: clip(Clip::audio(len, Sample::new(&file, Some(&file)), 1.0, false)) });
    c1.send(Cmd::Launch { track: 0, slot: 0 });
    let expect = render(&mut e1, (secs * SR as f64) as usize, 256);

    let (mut e2, mut c2) = setup();
    let head = (2.5 * RATE) as usize;
    let src = StreamSource::new(file.len() as u64, RATE, 0, &file[..head], Some(&file[..head]), false);
    c2.streamer.register(&src);
    c2.send(Cmd::SetClip { track: 0, slot: 0, clip: clip(Clip::streamed(len, src, 1.0, false)) });
    c2.send(Cmd::Launch { track: 0, slot: 0 });
    let mut rd = Reader { l: Arc::new(file), pending: None, last_end: vec![], now: 0.0 };
    preroll(&mut e2);
    let mut got = vec![0.0f32; expect.len()];
    for chunk in got.chunks_mut(512) {
        rd.step(&c2, 256.0 / SR as f64);
        e2.process(chunk, 2);
    }
    let misses = c2.shared.stream_misses.load(Relaxed);
    let diff = expect.iter().zip(&got).position(|(a, b)| a.to_bits() != b.to_bits());
    println!("streamed beats clip: {misses} frames missed, first difference {diff:?}");
    assert!(expect.iter().any(|&x| x != 0.0));
    assert_eq!((misses, diff), (0, None));
}

#[test]
fn a_launch_on_a_slice_start_plays_nothing_of_the_slice_before() {
    // Beat 0 holds a tone up to just before slice 1's pre-roll; the clip starts at
    // slice 1, whose first frames are silent: they must stay silent, not carry the tail
    // of beat 0 (where a slice played on would be) fading out.
    let n = 4;
    let file = beats_file(0.6, n, 0.59, |k| if k == 0 { 1_000.0 } else { 0.0 });
    let sl = slices(0.6, n, SliceLoop::Off);
    let start = sl.at[1].0.round() as u32;
    let mut region = warp(0.6);
    region.start = start;
    region.loop_start = start;
    // The slice starts on a whole tick, as the launch point does.
    let mut sl = sl;
    sl.at[1].0 = start as f64;
    let y = play(Clip::audio(BAR_TICKS, Sample::new(&file, Some(&file)), 1.0, false).with_region(region).with_slices(sl), 0.1);
    let first = y.iter().position(|&x| x != 0.0);
    let level = rms_db(&y[..SLICE_FADE as usize * 2]);
    println!("launch on slice 1: first sound at {first:?}, first {} frames at {level:.1} dB", SLICE_FADE as usize * 2);
    assert!(level <= -120.0, "{level:.1} dB of the slice before");
}

#[test]
fn beats_clip_follows_live_bpm_change_onto_new_grid() {
    let n = 8;
    // File has 1 beat per 0.5 s (120 BPM); each slice is a distinct short burst.
    let file = beats_file(0.5, n, 0.08, |k| 350.0 + 180.0 * k as f64);
    let (mut e, mut c) = setup();
    c.send(Cmd::SetBpm(120.0));
    c.send(Cmd::SetClip {
        track: 0,
        slot: 0,
        clip: Clip::audio(BAR_TICKS * 2, Sample::new(&file, Some(&file)), 1.0, false)
            .with_region(warp(0.5))
            .with_slices(slices(0.5, n, SliceLoop::Off)),
    });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    // Render 1 beat at 120 BPM (0.5 s), then jump to 160 BPM (0.375 s/beat).
    let beat0 = render(&mut e, (0.5 * SR as f64) as usize, 256);
    c.send(Cmd::SetBpm(160.0));
    let rest = render(&mut e, (1.5 * SR as f64) as usize, 256);
    let mono = |b: &[f32]| b.chunks(2).map(|f| f[0].abs() as f64).collect::<Vec<f64>>();
    let m0 = mono(&beat0);
    let mr = mono(&rest);
    assert!(m0.iter().copied().fold(0.0, f64::max) > 0.1, "beat 0 should be audible");
    // At 160 BPM, beats 1, 2, 3 land at 0.0 s, 0.375 s, 0.75 s into `rest`.
    for k in 0..3 {
        let center = (k as f64 * 0.375 * SR as f64) as usize;
        let win_peak = mr[center..(center + 4800).min(mr.len())].iter().copied().fold(0.0, f64::max);
        let gap_start = (center + (0.18 * SR as f64) as usize).min(mr.len());
        let gap_end = (center + (0.28 * SR as f64) as usize).min(mr.len());
        let gap_peak = mr[gap_start..gap_end].iter().copied().fold(0.0, f64::max);
        println!("160 BPM beat {}: peak={win_peak:.3}, gap={gap_peak:.4}", k + 1);
        assert!(win_peak > 0.1, "beat {} missing on 160 BPM grid", k + 1);
        assert!(gap_peak < 0.02, "beat {} leaked into gap: {gap_peak:.4}", k + 1);
    }
}
