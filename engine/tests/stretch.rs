//! Complex mode: a clip off its file's tempo is time-stretched to it, so it keeps its
//! pitch and its timing; at the file's own tempo the stretch gives the file back.

mod common;

use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use common::*;
use seqbeat_engine::{BAR_TICKS, Clip, Cmd, PPQ, Region, Request, Sample, StreamSource};

const RATE: f64 = 48_000.0;

/// Warp markers putting file second `beat * k` on clip beat `k`: at 120 BPM (a clip
/// beat is 0.5 s) the clip runs `beat / 0.5` times as fast as its file.
fn warp(beat: f64) -> Region {
    Region { start: 0, loop_start: 0, one_shot: false, warp: vec![(0.0, 0.0), (PPQ as f64, beat)] }
}

fn clip(file: &[f32], right: &[f32], beat: f64, bars: u32, attacks: &[f64]) -> Box<Clip> {
    Clip::audio(BAR_TICKS * bars, Sample::new(file, Some(right)), 1.0, false).with_region(warp(beat)).with_stretch(attacks)
}

/// Both channels of `secs` seconds of `clip` launched at 0, at 120 BPM.
fn play(clip: Box<Clip>, secs: f64) -> (Vec<f64>, Vec<f64>) {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let out = render(&mut e, (secs * SR as f64) as usize, 256);
    (out.chunks(2).map(|f| f[0] as f64).collect(), out.chunks(2).map(|f| f[1] as f64).collect())
}

fn tones(freqs: &[f64], amp: f64, secs: f64, rate: f64) -> Vec<f32> {
    (0..(secs * rate) as usize).map(|i| freqs.iter().map(|f| amp * (TAU * f * i as f64 / rate).sin()).sum::<f64>() as f32).collect()
}

/// Least-squares fit of sines at `freqs`: the error in dB against the fitted signal.
#[allow(clippy::needless_range_loop)]
fn fit_error(y: &[f64], freqs: &[f64]) -> f64 {
    let k = freqs.len() * 2;
    let col = |j: usize, i: usize| {
        let a = TAU * freqs[j / 2] * i as f64 / SR as f64;
        if j.is_multiple_of(2) { a.sin() } else { a.cos() }
    };
    let mut m = vec![vec![0.0; k + 1]; k];
    for i in 0..y.len() {
        for a in 0..k {
            let ca = col(a, i);
            for b in 0..k {
                m[a][b] += ca * col(b, i);
            }
            m[a][k] += ca * y[i];
        }
    }
    for p in 0..k {
        let piv = (p..k).max_by(|&a, &b| m[a][p].abs().total_cmp(&m[b][p].abs())).unwrap();
        m.swap(p, piv);
        for r in 0..k {
            if r != p {
                let f = m[r][p] / m[p][p];
                for c in p..=k {
                    m[r][c] -= f * m[p][c];
                }
            }
        }
    }
    let coef: Vec<f64> = (0..k).map(|a| m[a][k] / m[a][a]).collect();
    let (mut err, mut sig) = (0.0, 0.0);
    for (i, &x) in y.iter().enumerate() {
        let f: f64 = (0..k).map(|a| coef[a] * col(a, i)).sum();
        err += (x - f) * (x - f);
        sig += f * f;
    }
    10.0 * (err / sig).log10()
}

/// The frequency near `f0` whose sine fits `y` best, in cents off `f0`, and its error.
fn best_tone(y: &[f64], f0: f64) -> (f64, f64) {
    let (mut a, mut b) = (-3.0f64, 3.0f64);
    let at = |c: f64| fit_error(y, &[f0 * 2f64.powf(c / 1200.0)]);
    for _ in 0..40 {
        let (m1, m2) = (a + (b - a) * 0.382, a + (b - a) * 0.618);
        if at(m1) < at(m2) {
            b = m2;
        } else {
            a = m1;
        }
    }
    let c = (a + b) / 2.0;
    (c, at(c))
}

fn rms_db(y: &[f64]) -> f64 {
    10.0 * (y.iter().map(|x| x * x).sum::<f64>() / y.len() as f64).log10()
}

#[test]
fn at_its_files_tempo_the_stretch_gives_the_file_back() {
    // Three tones and noise, forced through the stretch at the file's own speed.
    let mut s = 7u64;
    let file: Vec<f32> = tones(&[220.0, 1_234.5, 7_000.0], 0.15, 6.0, RATE)
        .iter()
        .map(|&x| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            x + ((s >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.2
        })
        .collect();
    // A second warp segment past what plays keeps the clip off the direct path.
    let c = Clip::audio(BAR_TICKS * 4, Sample::new(&file, Some(&file)), 1.0, false)
        .with_region(Region { start: 0, loop_start: 0, one_shot: false, warp: vec![(0.0, 0.0), (8.0 * PPQ as f64, 4.0), (9.0 * PPQ as f64, 4.6)] })
        .with_stretch(&[1.0, 2.5]);
    let (l, _) = play(c, 3.0);
    let (mut err, mut sig) = (0.0, 0.0);
    for (i, &y) in l.iter().enumerate() {
        err += (y - file[i] as f64).powi(2);
        sig += (file[i] as f64).powi(2);
    }
    let db = 10.0 * (err / sig).log10();
    println!("stretch at speed 1: {db:.1} dB against the file");
    assert!(db <= -100.0, "{db:.1} dB");
}

#[test]
fn a_stretched_tone_keeps_its_pitch_at_any_speed() {
    for speed in [0.5, 0.94, 1.27, 1.66] {
        let file = tones(&[440.0], 0.25, 10.0, RATE);
        let (l, _) = play(clip(&file, &file, 0.5 * speed, 16, &[]), 4.0);
        let (cents, db) = best_tone(&l[24_000..168_000], 440.0);
        println!("speed {speed}: {cents:+.3} cents, error {db:.1} dB");
        assert!(cents.abs() <= 0.1 && db <= -60.0, "speed {speed}: {cents:+.3} cents, {db:.1} dB");
    }
}

#[test]
fn a_stretched_chord_keeps_its_notes_clean() {
    let f = [440.0, 554.365, 659.255];
    for speed in [0.8, 1.27] {
        let file = tones(&f, 0.12, 10.0, RATE);
        let (l, _) = play(clip(&file, &file, 0.5 * speed, 16, &[]), 4.0);
        let db = fit_error(&l[24_000..168_000], &f);
        println!("chord at speed {speed}: error {db:.1} dB");
        assert!(db <= -40.0, "speed {speed}: {db:.1} dB");
    }
}

#[test]
fn each_channel_keeps_its_own_tone() {
    let (a, b) = (tones(&[440.0], 0.25, 10.0, RATE), tones(&[660.0], 0.25, 10.0, RATE));
    let (l, r) = play(clip(&a, &b, 0.5 * 1.27, 16, &[]), 4.0);
    let (el, er) = (fit_error(&l[24_000..168_000], &[440.0]), fit_error(&r[24_000..168_000], &[660.0]));
    println!("left against 440 Hz {el:.1} dB, right against 660 Hz {er:.1} dB");
    assert!(el <= -60.0 && er <= -60.0, "{el:.1} / {er:.1} dB");
}

/// A file of clicks every `beat` seconds: a 3 kHz burst with a sharp attack, 30 ms long.
fn clicks(beat: f64, n: usize) -> (Vec<f32>, Vec<f64>) {
    let mut v = vec![0.0f32; ((n as f64 * beat + 1.0) * RATE) as usize];
    let at: Vec<f64> = (0..n).map(|k| 0.25 + k as f64 * beat).collect();
    for &t in &at {
        let a = (t * RATE) as usize;
        for j in 0..(0.03 * RATE) as usize {
            let x = j as f64 / RATE;
            v[a + j] = (0.5 * (-x / 0.008).exp() * (TAU * 3_000.0 * x).sin()) as f32;
        }
    }
    (v, at)
}

/// The output frame where `y` first reaches half the peak of the click near `near`.
fn attack(y: &[f64], near: usize) -> usize {
    let w = &y[near - 6_000..near + 6_000];
    let peak = w.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    near - 6_000 + w.iter().position(|x| x.abs() >= peak / 2.0).unwrap()
}

#[test]
fn stretched_clicks_land_on_their_beats() {
    for speed in [0.8, 1.27, 1.66] {
        let beat = 0.5 * speed;
        let (file, at) = clicks(beat, 24);
        let (l, _) = play(clip(&file, &file, beat, 16, &at), 8.0);
        // Click k is at file second 0.25 + k * beat: clip second (0.25 / beat + k) * 0.5.
        let (mut worst, mut pre) = (0.0f64, f64::NEG_INFINITY);
        for k in 1..14 {
            let want = (0.25 / beat + k as f64) * 0.5 * SR as f64;
            let got = attack(&l, want as usize);
            worst = worst.max((got as f64 - want).abs() / SR as f64 * 1_000.0);
            let g = got;
            let echo = rms_db(&l[g - 960..g - 48]) - rms_db(&l[g..g + 960]);
            pre = pre.max(echo);
        }
        println!("speed {speed}: worst attack {worst:.2} ms off its beat, pre-echo up to {pre:.1} dB");
        assert!(worst <= 2.0 && pre <= -25.0, "speed {speed}: {worst:.2} ms, pre-echo {pre:.1} dB");
    }
}

#[test]
fn a_loop_plays_its_own_end_then_its_start_never_the_file_after_it() {
    // 440 Hz up to the loop end at 2 s, then 1 kHz the clip never reaches.
    let mut file = tones(&[440.0], 0.25, 2.0, RATE);
    file.extend(tones(&[1_000.0], 0.25, 2.0, RATE));
    // One bar at 120 BPM is 2 s of clip; at speed 1.27 the loop holds 2 s of file, so
    // the clip is 2 / 1.27 s long.
    let speed = 1.27;
    let beat = 0.5 * speed;
    let len = (2.0 / beat * PPQ as f64).round() as u32;
    let c = Clip::audio(len, Sample::new(&file, Some(&file)), 1.0, false).with_region(warp(beat)).with_stretch(&[]);
    let (l, _) = play(c, 6.0);
    let loop_s = len as f64 / PPQ as f64 * 0.5;
    let mut worst = f64::NEG_INFINITY;
    for k in 1..3 {
        let seam = (k as f64 * loop_s * SR as f64) as usize;
        let w = &l[seam - 4_800..seam + 4_800];
        let db = fit_error(w, &[440.0, 1_000.0]) ;
        // Level of 1 kHz against 440 Hz around the seam.
        let leak = { let a = fit_one(w, 1_000.0); let b = fit_one(w, 440.0); 20.0 * (a / b).log10() };
        println!("seam {k}: 1 kHz at {leak:.1} dB of 440 Hz (two-tone fit error {db:.1} dB)");
        worst = worst.max(leak);
    }
    assert!(worst <= -40.0, "{worst:.1} dB");
}

/// Amplitude of the best sine at `f` in `y`.
fn fit_one(y: &[f64], f: f64) -> f64 {
    let w = TAU * f / SR as f64;
    let (mut s, mut c) = (0.0, 0.0);
    for (i, &x) in y.iter().enumerate() {
        s += x * (w * i as f64).sin();
        c += x * (w * i as f64).cos();
    }
    2.0 * (s * s + c * c).sqrt() / y.len() as f64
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
fn a_streamed_stretched_clip_plays_exactly_like_memory_with_a_slow_disk() {
    // Clicks over a chord at speed 0.8 looping over 6 s of file, streamed with a head
    // that covers the launch, every seek taking 0.8 s.
    let beat = 0.4;
    let (mut file, at) = clicks(beat, 30);
    for (x, t) in file.iter_mut().zip(tones(&[220.0, 330.0], 0.1, 13.0, RATE)) {
        *x += t;
    }
    let len = BAR_TICKS * 4;
    let mk = |c: Box<Clip>| c.with_region(warp(beat)).with_stretch(&at);
    let secs = 20.0;
    let (mut e1, mut c1) = setup();
    c1.send(Cmd::SetClip { track: 0, slot: 0, clip: mk(Clip::audio(len, Sample::new(&file, Some(&file)), 1.0, false)) });
    c1.send(Cmd::Launch { track: 0, slot: 0 });
    let expect = render(&mut e1, (secs * SR as f64) as usize, 256);

    let (mut e2, mut c2) = setup();
    let head = (2.5 * RATE) as usize;
    let src = StreamSource::new(file.len() as u64, RATE, 0, &file[..head], Some(&file[..head]), false);
    c2.streamer.register(&src);
    c2.send(Cmd::SetClip { track: 0, slot: 0, clip: mk(Clip::streamed(len, src, 1.0, false)) });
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
    println!("streamed stretched clip: {misses} frames missed, first difference {diff:?}");
    assert!(expect.iter().any(|&x| x != 0.0));
    assert_eq!((misses, diff), (0, None));
}

#[test]
fn a_44_1_khz_file_streamed_to_a_48_khz_engine_keeps_its_pitch_when_stretched() {
    let rate = 44_100.0;
    let file = tones(&[440.0], 0.25, 10.0, rate);
    let src = StreamSource::new(file.len() as u64, rate, 0, &file, Some(&file), false);
    let (mut e, mut c) = setup();
    c.streamer.register(&src);
    let cl = Clip::streamed(BAR_TICKS * 16, src, 1.0, false).with_region(warp(0.5 * 1.27)).with_stretch(&[]);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: cl });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let out = render(&mut e, 4 * SR as usize, 256);
    let l: Vec<f64> = out.chunks(2).map(|f| f[0] as f64).collect();
    let (cents, db) = best_tone(&l[24_000..168_000], 440.0);
    println!("44.1 kHz streamed at speed 1.27: {cents:+.3} cents, error {db:.1} dB, {} misses", c.shared.stream_misses.load(Relaxed));
    assert!(cents.abs() <= 0.1 && db <= -60.0, "{cents:+.3} cents, {db:.1} dB");
}

#[test]
fn a_chord_under_stretched_clicks_stays_clean_away_from_them_and_keeps_its_level() {
    // The frames next to an attack are cut there, which leaves an error of its own in the
    // 40 ms before it and after it: away from the attacks the chord is as clean as alone,
    // and next to them its level holds.
    let f = [220.0, 330.0, 440.0];
    for speed in [0.8, 1.27] {
        let beat = 0.5 * speed;
        let (mut file, at) = clicks(beat, 24);
        for (x, t) in file.iter_mut().zip(tones(&f, 0.1, 13.0, RATE)) {
            *x += t;
        }
        let (l, _) = play(clip(&file, &file, beat, 16, &at), 8.0);
        let (chord, _) = play(clip(&tones(&f, 0.1, 13.0, RATE), &tones(&f, 0.1, 13.0, RATE), beat, 16, &at), 8.0);
        let per = (SR as f64 / 110.0) as usize;
        let want = 10.0 * (3.0 * 0.01 / 2.0f64).log10();
        let (mut clean, mut level) = (f64::NEG_INFINITY, 0.0f64);
        for k in 1..12 {
            let a = ((0.25 / beat + k as f64) * 0.5 * SR as f64) as usize;
            let b = a + (0.5 * SR as f64) as usize;
            clean = clean.max(fit_error(&l[a + 3_840..b - 2_880], &f));
            // Level of the chord alone, with the same cuts, one 110 Hz period at a time.
            for x in (b - 6 * per..b + 3 * per).step_by(per) {
                level = level.max((rms_db(&chord[x..x + per]) - want).abs());
            }
        }
        println!("chord under clicks at speed {speed}: error from 80 ms after a click to 60 ms before the next {clean:.1} dB, level next to the clicks within {level:.2} dB");
        assert!(clean <= -50.0 && level <= 4.0, "speed {speed}: {clean:.1} dB, {level:.2} dB");
    }
}

#[test]
fn a_complex_clip_at_its_files_tempo_plays_the_file_directly() {
    let file = tones(&[440.0, 3_000.0], 0.2, 6.0, RATE);
    let plain = Clip::audio(BAR_TICKS * 4, Sample::new(&file, Some(&file)), 1.0, false).with_region(warp(0.5));
    let (a, _) = play(plain.clone(), 3.0);
    let (b, _) = play(plain.with_stretch(&[0.5, 1.5]), 3.0);
    let same = a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits());
    println!("at tempo, Complex mode plays bit for bit like the direct path: {same}");
    assert!(same);
}

#[test]
fn complex_clip_follows_live_bpm_ramp_without_pitch_drift_or_clicks() {
    let f0 = 440.0;
    let file = tones(&[f0], 0.5, 4.0, RATE);
    let (mut e, mut c) = setup();
    // Clip is warped at 120 BPM (0.5 s/beat); start at 168 BPM and ramp to 174 BPM.
    c.send(Cmd::SetBpm(168.0));
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: clip(&file, &file, 0.5, 4, &[]) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let mut out = Vec::new();
    let steps = 40;
    for i in 0..steps {
        let bpm = 168.0 + 6.0 * (i as f32 / (steps - 1) as f32);
        c.send(Cmd::SetBpm(bpm));
        let block = render(&mut e, 2560, 256); // ~53 ms per step (~2.1 s total)
        out.extend(block.chunks(2).map(|f| f[0] as f64));
    }
    // Check steady-state tail keeps pitch near 440 Hz and no big clicks.
    let tail = &out[out.len() / 2..];
    let (cents, err) = best_tone(tail, f0);
    let max_step = tail.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f64, f64::max);
    let max_expected_step = 0.6 * (TAU * f0 / SR as f64);
    println!("BPM ramp 168->174 Complex: pitch {cents:+.2} cents, fit err {err:.1} dB, max_step {max_step:.4} (sine limit {max_expected_step:.4})");
    assert!(cents.abs() < 15.0, "pitch drifted by {cents:+.2} cents during BPM ramp");
    assert!(err < -20.0, "unexpected distortion/error {err:.1} dB during BPM ramp");
    assert!(max_step < max_expected_step * 2.0, "click detected: max_step {max_step:.4} vs limit {max_expected_step:.4}");
}

#[test]
fn complex_clip_crossing_its_native_tempo_stays_smooth() {
    let f0 = 440.0;
    let file = tones(&[f0], 0.5, 4.0, RATE);
    let (mut e, mut c) = setup();
    // Clip is warped at 120 BPM; ramp from 118 -> 122 BPM across the AT_TEMPO bypass zone.
    c.send(Cmd::SetBpm(118.0));
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: clip(&file, &file, 0.5, 4, &[]) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let mut out = Vec::new();
    let steps = 40;
    for i in 0..steps {
        let bpm = 118.0 + 4.0 * (i as f32 / (steps - 1) as f32);
        c.send(Cmd::SetBpm(bpm));
        let block = render(&mut e, 1280, 256);
        out.extend(block.chunks(2).map(|f| f[0] as f64));
    }
    let tail = &out[out.len() / 2..];
    let max_step = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f64, f64::max);
    let (cents, err) = best_tone(tail, f0);
    println!("BPM cross 118->122 Complex: pitch {cents:+.2} cents, fit err {err:.1} dB, max_step {max_step:.4}");
    assert!(cents.abs() < 15.0, "pitch drifted by {cents:+.2} cents");
    assert!(max_step < 0.15, "large discontinuity crossing native tempo: {max_step:.4}");
}
