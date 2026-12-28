//! Reading a sample between its frames: the engine must not add audible error when a
//! file plays at another rate than its own (a 44.1 kHz file on a 48 kHz engine, a clip
//! re-pitched by warp markers), and must not fold tones above the output's Nyquist
//! frequency back into the audible band.
//!
//! The error is measured against the ideal tone: a sine of the known output frequency
//! is fitted to the output by least squares, and what is left over is the error.

mod common;

use common::*;
use seqbeat_engine::{BAR_TICKS, Clip, Cmd, PPQ, Region, Sample, StreamSource, interp};

const AMP: f32 = 0.25;

fn sine(freq: f64, rate: f64, frames: usize) -> Vec<f32> {
    (0..frames).map(|k| (AMP as f64 * (std::f64::consts::TAU * freq * k as f64 / rate).sin()) as f32).collect()
}

/// Left channel from 0.2 s to 1.8 s of a clip one bar (2 s) long, launched at 0.
fn steady(e: &mut seqbeat_engine::Engine) -> Vec<f64> {
    let out = render(e, (2.0 * SR) as usize, 256);
    let l: Vec<f64> = out.chunks(2).map(|f| f[0] as f64).collect();
    l[(0.2 * SR) as usize..(1.8 * SR) as usize].to_vec()
}

/// RMS of `y` and of what is left after fitting a sine at `freq` Hz (with offset):
/// returns (signal dB, error dB) relative to the tone's own RMS.
fn fit(y: &[f64], freq: f64) -> (f64, f64) {
    let w = std::f64::consts::TAU * freq / SR as f64;
    // Normal equations for a·sin + b·cos + c.
    let mut m = [[0.0f64; 3]; 3];
    let mut v = [0.0f64; 3];
    for (i, &x) in y.iter().enumerate() {
        let b = [(w * i as f64).sin(), (w * i as f64).cos(), 1.0];
        for r in 0..3 {
            v[r] += b[r] * x;
            for c in 0..3 {
                m[r][c] += b[r] * b[c];
            }
        }
    }
    let p = solve3(m, v);
    let mut err = 0.0;
    for (i, &x) in y.iter().enumerate() {
        let f = p[0] * (w * i as f64).sin() + p[1] * (w * i as f64).cos() + p[2];
        err += (x - f) * (x - f);
    }
    let rms = |s: f64| (s / y.len() as f64).sqrt();
    let tone = AMP as f64 / 2f64.sqrt();
    let all: f64 = y.iter().map(|x| x * x).sum();
    (20.0 * (rms(all) / tone).log10(), 20.0 * (rms(err) / tone).log10())
}

fn solve3(mut m: [[f64; 3]; 3], mut v: [f64; 3]) -> [f64; 3] {
    for c in 0..3 {
        let p = (c..3).max_by(|&a, &b| m[a][c].abs().total_cmp(&m[b][c].abs())).unwrap();
        m.swap(c, p);
        v.swap(c, p);
        for r in 0..3 {
            if r != c {
                let k = m[r][c] / m[c][c];
                for j in 0..3 {
                    m[r][j] -= k * m[c][j];
                }
                v[r] -= k * v[c];
            }
        }
    }
    [v[0] / m[0][0], v[1] / m[1][1], v[2] / m[2][2]]
}

/// A 44.1 kHz file streamed (the whole file in its head) on the 48 kHz engine: error dB.
fn file_44k(freq: f64) -> f64 {
    let rate = 44_100.0;
    let s = sine(freq, rate, (3.0 * rate) as usize);
    let src = StreamSource::new(s.len() as u64, rate, 0, &s, Some(&s), false);
    let (mut e, mut c) = setup();
    c.streamer.register(&src);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::streamed(BAR_TICKS, src, 1.0, false) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let (_, err) = fit(&steady(&mut e), freq);
    println!("44.1 kHz file, {freq} Hz: error {err:.1} dB");
    err
}

/// A 48 kHz sample re-pitched by warp markers to play `speed` times faster: (signal dB,
/// error dB) against a tone at `freq * speed`.
fn faster(freq: f64, speed: f64) -> (f64, f64) {
    let s = sine(freq, SR as f64, (4.0 * SR) as usize);
    let region = Region { start: 0, loop_start: 0, one_shot: false, warp: vec![(0.0, 0.0), (PPQ as f64, 0.5 * speed)] };
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS, Sample::new(&s, Some(&s)), 1.0, false).with_region(region) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let r = fit(&steady(&mut e), freq * speed);
    println!("{freq} Hz at {speed}x: output {:.1} dB, error {:.1} dB", r.0, r.1);
    r
}

#[test]
fn a_44_1_khz_file_on_a_48_khz_engine_adds_no_audible_error() {
    let cases = [(1_000.0, -70.0), (5_000.0, -70.0), (10_000.0, -70.0), (15_000.0, -70.0), (19_000.0, -60.0)];
    let bad: Vec<_> = cases.iter().map(|&(f, worst)| (f, file_44k(f), worst)).filter(|&(_, e, w)| e > w).collect();
    assert!(bad.is_empty(), "(Hz, error dB, limit dB): {bad:?}");
}

#[test]
fn a_tone_pushed_past_nyquist_by_a_faster_clip_is_removed_not_folded_back() {
    // 18 kHz at 1.5x is 27 kHz, above the 24 kHz Nyquist frequency: all that may be
    // left is what the filter lets through, folded back to 21 kHz.
    let (out, _) = faster(18_000.0, 1.5);
    assert!(out <= -70.0, "{out:.1} dB folded back");
}

#[test]
fn a_faster_clip_keeps_its_tones_clean() {
    let bad: Vec<_> = [1_000.0, 5_000.0, 10_000.0].iter().map(|&f| (f, faster(f, 1.5).1)).filter(|&(_, e)| e > -70.0).collect();
    assert!(bad.is_empty(), "(Hz, error dB) at 1.5x: {bad:?}");
}

#[test]
fn on_a_whole_frame_at_its_own_speed_the_kernel_gives_the_frame_unchanged() {
    // A clip at its own rate whose launch falls on a whole output frame plays its file
    // unchanged.
    let s = sine(7_000.0, SR as f64, 4_000);
    let t: Vec<f32> = s.iter().map(|x| x * 0.7 + 0.01).collect();
    let mut bad = 0;
    for k in 200..3_800i64 {
        let (first, n, sc) = interp::taps(k as f64, 1.0);
        let (a, b) = interp::sum(k as f64, first, sc, &s[first as usize..first as usize + n], &t[first as usize..first as usize + n]);
        bad += usize::from(a.to_bits() != s[k as usize].to_bits() || b.to_bits() != t[k as usize].to_bits());
    }
    assert_eq!(bad, 0, "{bad} frames changed");
}
