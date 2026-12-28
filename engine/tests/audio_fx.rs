//! The stock audio effects of step 2 and the 4x oversampler, measured.

use seqbeat_engine::devices::{autofilter, limiter::Limiter, saturator};
use seqbeat_engine::device::{Device, ProcessCtx};
use seqbeat_engine::dsp::Os4;
use seqbeat_engine::{DeviceKind, DeviceSlot};
use std::f64::consts::TAU;

const SR: f32 = 48_000.0;
/// Worst alias at 4x allowed per Saturator curve, from the measurement: the curves with a
/// corner (Soft Sine, Hard Curve, Digital Clip) make harmonics that fall off slowly.
const LIMIT: [f64; 6] = [-70.0, -60.0, -50.0, -50.0, -80.0, -45.0];

fn sine(f: f64, amp: f32, n: usize) -> Vec<f32> {
    (0..n).map(|i| amp * (TAU * f * i as f64 / SR as f64).sin() as f32).collect()
}

fn noise(n: usize, amp: f32, seed: u32) -> Vec<f32> {
    let mut s = seed.max(1);
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            amp * ((s >> 8) as f32 / 8_388_608.0 - 1.0)
        })
        .collect()
}

/// Amplitude and phase of frequency `f` in `x`, with a Hann window.
fn tone(x: &[f32], f: f64) -> (f64, f64) {
    let n = x.len() as f64;
    let (mut re, mut im, mut wsum) = (0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (TAU * i as f64 / n).cos();
        let a = TAU * f * i as f64 / SR as f64;
        re += w * v as f64 * a.cos();
        im -= w * v as f64 * a.sin();
        wsum += w;
    }
    (2.0 * (re * re + im * im).sqrt() / wsum, im.atan2(re))
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

/// Runs a device over a stereo signal (the same on both sides unless `right` is given)
/// in blocks of `block`, with a playing transport at `bpm` starting at quarter `ppq0`.
fn run(d: &mut dyn Device, left: &[f32], right: Option<&[f32]>, block: &mut dyn FnMut() -> usize, bpm: f32, ppq0: f64) -> (Vec<f32>, Vec<f32>) {
    let mut l = left.to_vec();
    let mut r = right.map(|r| r.to_vec()).unwrap_or_else(|| left.to_vec());
    let mut i = 0;
    while i < l.len() {
        let n = block().min(l.len() - i);
        let mut ctx = ProcessCtx::stopped(SR, bpm);
        ctx.playing = true;
        ctx.ppq = ppq0 + i as f64 * bpm as f64 / 60.0 / SR as f64;
        d.process(&[], &mut l[i..i + n], &mut r[i..i + n], &ctx);
        i += n;
    }
    (l, r)
}

fn blocks(n: usize) -> impl FnMut() -> usize {
    move || n
}

fn slot(kind: DeviceKind, params: &[(usize, f32)]) -> DeviceSlot {
    let mut s = DeviceSlot::new(kind, SR);
    for &(i, v) in params {
        s.set_param(i, v);
    }
    s
}

fn roundtrip(x: &[f32]) -> Vec<f32> {
    let mut os = Os4::default();
    x.iter().map(|&v| { let u = os.up(v); os.down(u) }).collect()
}

// ---- oversampler -----------------------------------------------------------------

#[test]
fn the_oversampler_is_flat_to_20k_and_delays_low_frequencies_by_about_5_samples() {
    let n = SR as usize;
    for (f, max_db) in [(100.0, 0.001), (1000.0, 0.001), (10_000.0, 0.001), (20_000.0, 0.001)] {
        let x = sine(f, 0.5, n);
        let y = roundtrip(&x);
        let (a0, p0) = tone(&x[n / 2..], f);
        let (a1, p1) = tone(&y[n / 2..], f);
        let gain = db(a1 / a0);
        let delay = ((p0 - p1).rem_euclid(TAU)) / (TAU * f / SR as f64);
        eprintln!("oversampler at {f} Hz: {gain:+.5} dB, delay {delay:.3} samples");
        assert!(gain.abs() < max_db, "{f} Hz: {gain} dB");
        if f <= 1000.0 {
            assert!((4.0..6.0).contains(&delay), "{f} Hz: delay {delay}");
        }
    }
    // Above the base Nyquist nothing gets through: a 30 kHz tone made at 4x and brought
    // down is gone.
    let mut os = Os4::default();
    let hi: Vec<f32> = (0..n)
        .map(|i| {
            let u: [f32; 4] = std::array::from_fn(|k| 0.5 * (TAU * 30_000.0 * (4 * i + k) as f64 / (4.0 * SR as f64)).sin() as f32);
            os.down(u)
        })
        .collect();
    let left = db(rms(&hi[n / 2..]) / (0.5 / 2f64.sqrt()));
    eprintln!("30 kHz at 4x brought down: {left:.1} dB");
    assert!(left < -90.0, "30 kHz leaks at {left} dB");
}

/// Worst alias of a 4.5 kHz tone through `shape`: the strongest component on the 1.5 kHz
/// grid that is not a harmonic below Nyquist, relative to the fundamental.
fn worst_alias(y: &[f32]) -> f64 {
    let f0 = 4500.0;
    let (a0, _) = tone(y, f0);
    let mut worst = f64::MIN;
    for k in 1..16 {
        let f = 1500.0 * k as f64;
        if (f / f0).fract() == 0.0 {
            continue;
        }
        worst = worst.max(db(tone(y, f).0 / a0));
    }
    worst
}

#[test]
fn saturation_at_4x_folds_back_at_least_25_db_less_than_without_oversampling() {
    let n = SR as usize;
    let x = sine(4500.0, 0.5, n);
    let mut got = Vec::new();
    for curve in 0..6u8 {
        let naive: Vec<f32> = x.iter().map(|&v| saturator::shape(curve, v * 15.85)).collect();
        let mut s = slot(DeviceKind::Saturator, &[(0, 24.0), (1, curve as f32)]);
        let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
        let (a, b) = (worst_alias(&naive[n / 4..]), worst_alias(&y[n / 4..]));
        eprintln!("{:?} at +24 dB: worst alias {a:.1} dB without oversampling, {b:.1} dB at 4x", saturator::CURVES[curve as usize]);
        got.push((curve, a, b));
    }
    for (curve, a, b) in got {
        assert!(b < LIMIT[curve as usize] && a - b > 25.0, "curve {curve}: {a} dB -> {b} dB");
    }
    // Drive at its default and at its maximum, where a 0.5 tone becomes nearly square.
    for (gain_db, limit) in [(9.0f32, -70.0), (36.0, -35.0)] {
        let g = 10f32.powf(gain_db / 20.0);
        let naive: Vec<f32> = x.iter().map(|&v| (v * g).tanh()).collect();
        let mut d = slot(DeviceKind::Drive, &[(0, gain_db), (1, 20_000.0), (3, 0.0)]);
        let (y, _) = run(d.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
        let (a, b) = (worst_alias(&naive[n / 4..]), worst_alias(&y[n / 4..]));
        eprintln!("Drive at +{gain_db} dB: worst alias {a:.1} dB without oversampling, {b:.1} dB at 4x");
        assert!(b < limit && a - b > 15.0, "Drive +{gain_db} dB: {a} -> {b} dB");
    }
}

#[test]
fn saturator_and_drive_dry_is_the_oversampled_input_and_quiet_signals_pass_unchanged() {
    let x = noise(20_000, 0.5, 7);
    let want = roundtrip(&x);
    for kind in [DeviceKind::Saturator, DeviceKind::Drive] {
        let mix = if kind == DeviceKind::Saturator { 3 } else { 2 };
        let out = if kind == DeviceKind::Saturator { (2, 0.0) } else { (3, 0.0) };
        let mut s = slot(kind, &[(mix, 0.0), out]);
        let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(100), 120.0, 0.0);
        assert_eq!(y, want, "{kind:?} at mix 0");
    }
    // A -40 dB tone through Analog Clip at -12 dB drive: the curve is linear there.
    let x = sine(1000.0, 0.01, 48_000);
    let mut s = slot(DeviceKind::Saturator, &[(0, 0.0), (2, 0.0)]);
    let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
    let g = db(tone(&y[24_000..], 1000.0).0 / tone(&x[24_000..], 1000.0).0);
    eprintln!("Saturator, -40 dB tone at 0 dB drive: {g:+.4} dB");
    assert!(g.abs() < 0.01, "{g} dB");
}

// ---- limiter ---------------------------------------------------------------------

#[test]
fn the_limiter_never_passes_the_ceiling_and_leaves_quiet_audio_untouched() {
    for mode in [0.0, 1.0] {
        for (gain, ceiling) in [(24.0, -1.0), (0.0, -6.0), (12.0, -0.3), (6.0, -24.0)] {
            let mut x = noise(96_000, 4.0, 3);
            for (i, v) in x.iter_mut().enumerate() {
                *v *= if (i / 4000) % 3 == 0 { 1.0 } else { 0.05 };
            }
            let mut lim = Limiter::new(SR);
            for (i, v) in [(0, gain), (1, ceiling), (4, mode)] {
                lim.set_param(i, v);
            }
            let (l, r) = run(&mut lim, &x, Some(&noise(96_000, 2.0, 11)), &mut blocks(77), 120.0, 0.0);
            let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, v| m.max(v.abs()));
            let c = 10f32.powf(ceiling / 20.0);
            eprintln!("limiter mode {mode} +{gain} dB into {ceiling} dB: peak {:.6} dB", 20.0 * peak.log10());
            assert!(peak <= c * (1.0 + 1e-6), "peak {peak} over {c}");
            assert_eq!(lim.safety(), 0, "the instant cut acted");
        }
    }
    // Below the ceiling: the input itself, bit for bit, as late as the limiter says.
    // White noise at 0.9 has true peaks over 0 dBFS between its samples, which True Peak
    // mode rightly limits: it gets noise at 0.4.
    for (mode, late, amp) in [(0.0, 144usize, 0.9), (1.0, 177, 0.4)] {
        let x = noise(48_000, amp, 5);
        let mut s = slot(DeviceKind::Limiter, &[(1, 0.0), (4, mode)]);
        assert_eq!(s.latency(), late as u32);
        let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
        assert!(y[..late].iter().all(|v| *v == 0.0));
        let changed = y[late..].iter().zip(&x).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
        assert_eq!(changed, 0, "mode {mode}: below the ceiling the limiter changed {changed} samples");
    }
}

#[test]
fn the_limiter_reports_its_lookahead_as_latency() {
    for (look, mode, want) in [(0.0, 0.0, 72), (1.0, 0.0, 144), (2.0, 0.0, 288), (0.0, 1.0, 105), (1.0, 1.0, 177), (2.0, 1.0, 321)] {
        let s = slot(DeviceKind::Limiter, &[(3, look), (4, mode)]);
        assert_eq!(s.latency(), want, "lookahead {look} mode {mode}");
    }
    // The default is 3 ms, True Peak.
    assert_eq!(DeviceSlot::new(DeviceKind::Limiter, SR).latency(), 177);
}

#[test]
fn the_limiter_comes_back_with_its_release() {
    let mut lim = Limiter::new(SR);
    for (i, v) in [(0, 0.0), (1, -0.3), (2, 100.0), (4, 0.0)] {
        lim.set_param(i, v);
    }
    // 10 ms at 10 times the ceiling, then a quiet level the limiter does not need to touch.
    let c = 10f32.powf(-0.3 / 20.0);
    let quiet = 0.01f32;
    let mut x = vec![10.0 * c; 480];
    x.extend(vec![quiet; 48_000]);
    let (y, _) = run(&mut lim, &x, None, &mut blocks(16), 120.0, 0.0);
    // The output is 144 samples late: the quiet part starts there at 480 + 144.
    let from = 480 + 144;
    let at = y[from..].iter().position(|v| *v >= quiet * 10f32.powf(-1.0 / 20.0)).expect("never came back");
    let ms = at as f64 / SR as f64 * 1000.0;
    eprintln!("limiter at 0.1 gain back within 1 dB in {ms:.1} ms (release 100 ms)");
    // Prediction: 211.1 ms of release (ln(0.9 / 0.109) x 100 ms) plus about 1.9 ms of hold
    // and averaging, as the master measured: 213.0.
    assert!((212.0..214.0).contains(&ms), "{ms} ms");
}

// ---- utility ---------------------------------------------------------------------

#[test]
fn utility_is_exact_at_its_defaults_and_does_what_each_control_says() {
    let (l, r) = (noise(4096, 0.8, 1), noise(4096, 0.8, 2));
    let mut u = slot(DeviceKind::Utility, &[]);
    assert_eq!(run(u.dev.as_mut(), &l, Some(&r), &mut blocks(100), 120.0, 0.0), (l.clone(), r.clone()), "defaults");
    // Past the 256-sample glide.
    let tail = 512;
    let check = |params: &[(usize, f32)], f: &dyn Fn(f32, f32) -> (f32, f32), tol: f32, what: &str| {
        let mut u = slot(DeviceKind::Utility, &[]);
        for &(i, v) in params {
            u.set_param(i, v);
        }
        let (a, b) = run(u.dev.as_mut(), &l, Some(&r), &mut blocks(64), 120.0, 0.0);
        for i in tail..l.len() {
            let (wa, wb) = f(l[i], r[i]);
            assert!((a[i] - wa).abs() <= tol && (b[i] - wb).abs() <= tol, "{what} at {i}: {} {} want {wa} {wb}", a[i], b[i]);
        }
    };
    check(&[(3, 0.0)], &|a, b| (0.5 * (a + b), 0.5 * (a + b)), 0.0, "width 0");
    check(&[(3, 2.0)], &|a, b| (0.5 * (a + b) + (a - b), 0.5 * (a + b) - (a - b)), 1e-6, "width 200%");
    check(&[(4, 1.0)], &|a, b| (-a, b), 0.0, "invert L");
    check(&[(5, 1.0)], &|a, b| (a, -b), 0.0, "invert R");
    check(&[(1, 1.0)], &|_, _| (0.0, 0.0), 0.0, "mute");
    check(&[(2, 1.0)], &|_, b| (0.0, b), 0.0, "balance right");
    check(&[(2, -0.5)], &|a, b| (a, 0.5 * b), 0.0, "balance half left");
    check(&[(0, 20.0 * 2f32.log10())], &|a, b| (2.0 * a, 2.0 * b), 1e-5, "gain +6.02 dB");
    // A gain change glides: no step larger than the signal's own between two samples.
    let mut u = slot(DeviceKind::Utility, &[]);
    let x = vec![0.5f32; 1024];
    let mut ctx_l = x.clone();
    let mut ctx_r = x.clone();
    u.dev.process(&[], &mut ctx_l[..100], &mut ctx_r[..100], &ProcessCtx::stopped(SR, 120.0));
    u.set_param(1, 1.0);
    u.dev.process(&[], &mut ctx_l[100..], &mut ctx_r[100..], &ProcessCtx::stopped(SR, 120.0));
    let step = ctx_l.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
    eprintln!("utility mute: largest step {step:.5} (0.5 / 256 = {:.5})", 0.5 / 256.0);
    assert!(step <= 0.5 / 256.0 + 1e-6, "mute clicks: step {step}");
}

// ---- drum buss -------------------------------------------------------------------

/// Kick-like hits: a 60 ms decaying 100 Hz burst every half second.
fn hits(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = (i % 24_000) as f64 / SR as f64;
            (0.6 * (-t / 0.06).exp() * (TAU * 100.0 * t).sin()) as f32
        })
        .collect()
}

#[test]
fn drum_buss_dry_is_the_oversampled_input() {
    let x = noise(20_000, 0.7, 9);
    let mut d = slot(DeviceKind::DrumBuss, &[(9, 0.0)]);
    let (y, _) = run(d.dev.as_mut(), &x, None, &mut blocks(100), 120.0, 0.0);
    assert_eq!(y, roundtrip(&x));
}

#[test]
fn drum_buss_boom_rings_at_its_frequency_and_decay_sets_how_long() {
    // A kick every half second, 2400 samples into each half second.
    let x: Vec<f32> = hits(96_000 + 2400).split_off(24_000 - 2400);
    let measure = |boom: f32, decay: f32| {
        let mut d = slot(DeviceKind::DrumBuss, &[(2, 0.0), (6, boom), (7, 60.0), (8, decay)]);
        let (y, _) = run(d.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
        // The second hit, from 50 ms before it to 450 ms after.
        let hit = &y[24_000..48_000];
        let peak = hit.iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
        (tone(hit, 60.0).0, db(tone(&hit[2400 + 4800..2400 + 14_400], 60.0).0 / peak))
    };
    let (off, _) = measure(0.0, 0.5);
    let (on, short) = measure(1.0, 0.0);
    let (_, long) = measure(1.0, 1.0);
    eprintln!("boom: 60 Hz {:+.1} dB with boom at 100%; 60 Hz from 100 to 300 ms after the hit, re its peak: {short:.1} dB at decay 0, {long:.1} dB at decay 100%",
              db(on / off));
    assert!(db(on / off) > 6.0, "boom adds {} dB", db(on / off));
    assert!(long - short > 10.0, "decay changes the ring by {} dB", long - short);
}

#[test]
fn drum_buss_transients_raise_and_lower_the_attack_and_damp_cuts_the_top() {
    let x = hits(96_000);
    let attack = |t: f32| {
        let mut d = slot(DeviceKind::DrumBuss, &[(2, 0.0), (5, t)]);
        let (y, _) = run(d.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
        let hit = &y[48_000..72_000];
        db(rms(&hit[..240]) / rms(&hit[2400..4800]))
    };
    let (minus, zero, plus) = (attack(-1.0), attack(0.0), attack(1.0));
    eprintln!("transients: first 5 ms vs 50-100 ms: {minus:.1} dB at -100%, {zero:.1} dB at 0, {plus:.1} dB at +100%");
    assert!(plus - zero > 3.0 && zero - minus > 3.0, "{minus} {zero} {plus}");

    let s = sine(8000.0, 0.05, 48_000);
    let level = |damp: f32| {
        let mut d = slot(DeviceKind::DrumBuss, &[(2, 0.0), (4, damp)]);
        let (y, _) = run(d.dev.as_mut(), &s, None, &mut blocks(256), 120.0, 0.0);
        tone(&y[24_000..], 8000.0).0
    };
    let cut = db(level(1000.0) / level(20_000.0));
    eprintln!("damp at 1 kHz: 8 kHz {cut:.1} dB");
    assert!(cut < -30.0, "{cut} dB");
}

// ---- auto filter -----------------------------------------------------------------

#[test]
fn auto_filter_output_does_not_depend_on_block_sizes() {
    let x = noise(96_000, 0.5, 4);
    // Random at 1/16, synced, with the envelope and a stereo offset.
    let params = [(3, 0.7), (6, 1.0), (7, 5.0), (10, 0.0), (11, 90.0)];
    let mut a = slot(DeviceKind::AutoFilter, &params);
    let reference = run(a.dev.as_mut(), &x, None, &mut blocks(256), 128.0, 0.0);
    for list in [vec![1usize], vec![7], vec![117, 3, 256, 64], vec![5999, 1, 6001]] {
        let mut b = slot(DeviceKind::AutoFilter, &params);
        let mut k = 0;
        let got = run(b.dev.as_mut(), &x, None, &mut || {
            k += 1;
            list[(k - 1) % list.len()]
        }, 128.0, 0.0);
        let diff = reference.0.iter().zip(&got.0).chain(reference.1.iter().zip(&got.1)).fold(0.0f32, |m, (p, q)| m.max((p - q).abs()));
        assert!(diff < 1e-4, "blocks {list:?}: differs by {diff}");
    }
}

/// RMS of each sixteenth of a beat over beats 2..8, as offsets of the loudest one.
fn loudest_sixteenths(y: &[f32], bpm: f64, start_ppq: f64) -> Vec<usize> {
    let spq = SR as f64 * 60.0 / bpm;
    (2..8)
        .map(|beat| {
            let slice = |k: usize| {
                let q = beat as f64 + k as f64 / 16.0 - start_ppq;
                let a = (q * spq) as usize;
                rms(&y[a..a + (spq / 16.0) as usize])
            };
            (0..16).max_by(|&a, &b| slice(a).total_cmp(&slice(b))).unwrap()
        })
        .collect()
}

#[test]
fn a_synced_auto_filter_lfo_follows_the_song_position() {
    // Sine LFO, a quarter note long, three octaves each way, around 1 kHz.
    let params = [(1, 1000.0), (2, 0.0), (6, 1.0), (10, 2.0)];
    let x = noise(6 * 48_000, 0.5, 8);
    for (bpm, start) in [(120.0, 0.0), (120.0, 0.5), (97.0, 0.0), (174.0, 0.25)] {
        let mut d = slot(DeviceKind::AutoFilter, &params);
        let (y, _) = run(d.dev.as_mut(), &x, None, &mut blocks(256), bpm as f32, start);
        let at = loudest_sixteenths(&y, bpm, start);
        eprintln!("auto filter synced at {bpm} BPM from quarter {start}: loudest sixteenth of each beat {at:?}");
        // The sine peaks a quarter into its cycle: sixteenth 4 of the beat, give or take one
        // for the filter's own lag and the noise.
        assert!(at.iter().all(|&k| (3..=5).contains(&k)), "{at:?}");
    }
}

#[test]
fn auto_filter_envelope_opens_the_filter_and_the_types_filter() {
    let x = sine(4000.0, 0.5, 48_000);
    let level = |env: f32| {
        let mut d = slot(DeviceKind::AutoFilter, &[(1, 200.0), (2, 0.0), (3, env)]);
        let (y, _) = run(d.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
        tone(&y[24_000..], 4000.0).0
    };
    let open = db(level(1.0) / level(0.0));
    eprintln!("auto filter envelope at 100%: a 4 kHz tone at 0.5 comes up {open:.1} dB");
    assert!(open > 15.0, "{open} dB");

    let pass = |kind: f32, f: f64| {
        let s = sine(f, 0.5, 48_000);
        let mut d = slot(DeviceKind::AutoFilter, &[(0, kind), (1, 1000.0), (2, 0.0)]);
        let (y, _) = run(d.dev.as_mut(), &s, None, &mut blocks(256), 120.0, 0.0);
        db(tone(&y[24_000..], f).0 / 0.5)
    };
    let (lp, notch, hp) = (pass(0.0, 100.0), pass(3.0, 1000.0), pass(2.0, 100.0));
    eprintln!("auto filter at 1 kHz: low pass at 100 Hz {lp:.2} dB, notch at 1 kHz {notch:.1} dB, high pass at 100 Hz {hp:.1} dB");
    assert!(lp.abs() < 0.5 && notch < -30.0 && hp < -30.0);
    let _ = autofilter::lfo(0, 0.0);
}

// ---- cost --------------------------------------------------------------------------

/// `cargo test --release --test audio_fx cost -- --ignored --nocapture`
#[test]
#[ignore]
fn cost() {
    let x = noise(48_000 * 4, 0.5, 2);
    for kind in [DeviceKind::Drive, DeviceKind::Saturator, DeviceKind::DrumBuss, DeviceKind::Limiter, DeviceKind::Utility, DeviceKind::AutoFilter] {
        let mut d = slot(kind, &[]);
        if kind == DeviceKind::DrumBuss {
            for (i, v) in [(1, 1.0), (3, 0.5), (4, 5000.0), (5, 0.5), (6, 0.5)] {
                d.set_param(i, v);
            }
        }
        if kind == DeviceKind::AutoFilter {
            d.set_param(6, 0.5);
        }
        let t = std::time::Instant::now();
        let _ = run(d.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
        let s = t.elapsed().as_secs_f64();
        eprintln!("{kind:?}: {:.1}% of one core per instance at 48 kHz stereo", 100.0 * s / 4.0);
    }
}

// ---- EQ Three ----------------------------------------------------------------------

/// The EQ's gain at `f` in dB, measured on a sine after a quarter second of settling.
fn eq_gain(params: &[(usize, f32)], f: f64) -> f64 {
    let n = SR as usize;
    let x = sine(f, 0.5, n);
    let mut s = slot(DeviceKind::Eq3, params);
    let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
    db(tone(&y[n / 4..], f).0 / 0.5)
}

#[test]
fn eq_three_is_flat_at_zero_and_its_crossovers_sum_back() {
    for slope in [0.0, 1.0] {
        for f in [30.0, 100.0, 250.0, 1000.0, 2500.0, 8000.0, 16_000.0, 20_000.0] {
            let g = eq_gain(&[(5, slope)], f);
            eprintln!("eq three slope {slope} at {f} Hz: {g:+.4} dB");
            // Prediction: Linkwitz-Riley crossovers sum to an all-pass.
            assert!(g.abs() < 0.01, "slope {slope}, {f} Hz: {g} dB");
        }
    }
}

#[test]
fn eq_three_kills_a_band_at_the_bottom_of_its_knob() {
    let kill = seqbeat_engine::devices::eq3::KILL_DB;
    // Low killed, crossover 250 Hz, 50 Hz: what is left is the low crossover's high-pass,
    // |HP|^2 = r^4 / (1 + r^4) at 24 dB (r = 0.2): -55.9 dB; r^8 at 48 dB: -111.8 dB.
    let lo24 = eq_gain(&[(0, kill)], 50.0);
    let lo48 = eq_gain(&[(0, kill), (5, 1.0)], 50.0);
    // High killed, crossover 2500 Hz, 10 kHz: the high crossover's low-pass. The analog
    // formula gives -48.2 dB (r = 4), but at 10 kHz the digital filter's zero at Nyquist
    // takes 5.2 dB more: the biquads' exact response there is -53.40 dB.
    let hi24 = eq_gain(&[(2, kill)], 10_000.0);
    // Mid killed, 1 kHz: the low band (-48.2 dB) and the high band (-32.0 dB) together.
    let mid24 = eq_gain(&[(1, kill)], 1000.0);
    // Low +6 dB, 40 Hz: the low band, nearly all of it.
    let boost = eq_gain(&[(0, 6.0)], 40.0);
    eprintln!("eq three kills: low at 50 Hz {lo24:.1} dB (24), {lo48:.1} dB (48); high at 10 kHz {hi24:.1} dB; mid at 1 kHz {mid24:.1} dB; low +6 at 40 Hz {boost:+.2} dB");
    assert!((lo24 + 55.9).abs() < 0.5, "{lo24}");
    assert!(lo48 < -105.0, "{lo48}");
    assert!((hi24 + 53.4).abs() < 0.3, "{hi24}");
    assert!((-33.0..-30.0).contains(&mid24), "{mid24}");
    assert!((boost - 6.0).abs() < 0.1, "{boost}");
}

#[test]
fn the_compressor_makeup_also_cuts() {
    // A -20 dBFS tone under a 0 dB threshold: no compression, only the makeup gain.
    let n = SR as usize;
    let x = sine(1000.0, 0.1, n);
    let mut s = slot(DeviceKind::Compressor, &[(0, 0.0), (4, -12.0), (5, 1.0)]);
    let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
    let g = db(tone(&y[n / 4..], 1000.0).0 / 0.1);
    eprintln!("compressor makeup -12 dB: {g:+.3} dB");
    assert!((g + 12.0).abs() < 0.01, "{g}");
}

// ---- EQ Eight ----------------------------------------------------------------------

use seqbeat_engine::devices::eq8::{self, PER_BAND};
use std::f32::consts::FRAC_1_SQRT_2;

/// Band `b`'s parameter `p` (0 On, 1 Type, 2 Freq, 3 Gain, 4 Q).
fn bp(b: usize, p: usize) -> usize {
    b * PER_BAND + p
}

/// Band 4 (index 3, a bell at 500 Hz by default) as `ty` at `f`, `gain`, `q`; other bands
/// at their defaults (neutral).
fn one_band(ty: u8, f: f32, gain: f32, q: f32) -> Vec<(usize, f32)> {
    vec![(bp(3, 0), 1.0), (bp(3, 1), ty as f32), (bp(3, 2), f), (bp(3, 3), gain), (bp(3, 4), q)]
}

/// EQ Eight's gain at `f` in dB on the left channel; with `side`, the right channel gets
/// the left's opposite (a pure side signal), otherwise the same (a pure mid signal).
fn eq8_gain(params: &[(usize, f32)], f: f64, side: bool) -> f64 {
    let n = SR as usize;
    let x = sine(f, 0.5, n);
    let r: Vec<f32> = x.iter().map(|v| if side { -v } else { *v }).collect();
    let mut s = slot(DeviceKind::EqEight, params);
    let (y, _) = run(s.dev.as_mut(), &x, Some(&r), &mut blocks(256), 120.0, 0.0);
    db(tone(&y[n / 4..], f).0 / 0.5)
}

#[test]
fn eq_eight_is_exact_at_its_defaults_and_with_scale_at_zero() {
    let (l, r) = (noise(20_000, 0.5, 3), noise(20_000, 0.5, 4));
    for params in [vec![], vec![(eq8::SCALE, 0.0), (bp(4, 3), 9.0), (bp(1, 3), -6.0)]] {
        let mut s = slot(DeviceKind::EqEight, &params);
        let (yl, yr) = run(s.dev.as_mut(), &l, Some(&r), &mut blocks(100), 120.0, 0.0);
        assert!(yl == l && yr == r, "{params:?}");
    }
}

#[test]
fn eq_eight_filters_measure_as_designed() {
    use eq8::*;
    // Predictions from the analog prototypes (at these frequencies the digital filters are
    // within a tenth of a dB of them):
    // a bell +6 dB, Q 1, at 1 kHz: +6.00 there, nothing at 50 Hz;
    let bell = eq8_gain(&one_band(BELL, 1000.0, 6.0, 1.0), 1000.0, false);
    let bell_far = eq8_gain(&one_band(BELL, 1000.0, 6.0, 1.0), 50.0, false);
    // Butterworth 8th order at 100 Hz: -3.01 dB there, 1/sqrt(1 + 2^16) = -48.16 dB an
    // octave below, flat at 1 kHz; at Q 2 the resonant section peaks above 0 dB near 100 Hz;
    let lc48 = eq8_gain(&one_band(LOW_CUT_48, 100.0, 0.0, FRAC_1_SQRT_2), 100.0, false);
    let lc48_oct = eq8_gain(&one_band(LOW_CUT_48, 100.0, 0.0, FRAC_1_SQRT_2), 50.0, false);
    let lc48_pass = eq8_gain(&one_band(LOW_CUT_48, 100.0, 0.0, FRAC_1_SQRT_2), 1000.0, false);
    let lc48_res = eq8_gain(&one_band(LOW_CUT_48, 100.0, 0.0, 2.0), 110.0, false);
    // 2nd order at 100 Hz, an octave below: 1/sqrt(1 + 2^4) = -12.30 dB;
    let lc12 = eq8_gain(&one_band(LOW_CUT_12, 100.0, 0.0, FRAC_1_SQRT_2), 50.0, false);
    // 8th order low-pass at 1 kHz, an octave above: -48.2 dB (the bilinear transform
    // makes it a little steeper at 2 kHz);
    let hc48 = eq8_gain(&one_band(HIGH_CUT_48, 1000.0, 0.0, FRAC_1_SQRT_2), 2000.0, false);
    // a low shelf of -12 dB at 100 Hz: half of it (-6 dB) at 100 Hz, nearly all of it at
    // 10 Hz... measured at 20 Hz (-11.5 to -12), none at 2 kHz;
    let ls_mid = eq8_gain(&one_band(LOW_SHELF, 100.0, -12.0, FRAC_1_SQRT_2), 100.0, false);
    let ls_low = eq8_gain(&one_band(LOW_SHELF, 100.0, -12.0, FRAC_1_SQRT_2), 20.0, false);
    let ls_high = eq8_gain(&one_band(LOW_SHELF, 100.0, -12.0, FRAC_1_SQRT_2), 2000.0, false);
    // a high shelf of +6 dB at 2 kHz: +3 dB there;
    let hs = eq8_gain(&one_band(HIGH_SHELF, 2000.0, 6.0, FRAC_1_SQRT_2), 2000.0, false);
    // a notch at 1 kHz: deep at 1 kHz;
    let notch = eq8_gain(&one_band(NOTCH, 1000.0, 0.0, 1.0), 1000.0, false);
    // Scale 50% halves the bell, Output -6 dB lowers everything.
    let mut half = one_band(BELL, 1000.0, 6.0, 1.0);
    half.push((SCALE, 0.5));
    let scaled = eq8_gain(&half, 1000.0, false);
    let out = eq8_gain(&[(OUTPUT, -6.0)], 300.0, false);
    eprintln!(
        "eq eight: bell {bell:+.3} (50 Hz {bell_far:+.3}); low cut 48 {lc48:+.2} at fc, {lc48_oct:+.2} an octave below, {lc48_pass:+.3} at 1 kHz, Q 2 at 110 Hz {lc48_res:+.2}; \
         low cut 12 {lc12:+.2}; high cut 48 {hc48:+.2}; low shelf {ls_mid:+.2} / {ls_low:+.2} / {ls_high:+.3}; high shelf {hs:+.2}; notch {notch:.1}; scale 50% {scaled:+.3}; output {out:+.3}"
    );
    assert!((bell - 6.0).abs() < 0.02 && bell_far.abs() < 0.05);
    assert!((lc48 + 3.01).abs() < 0.1 && (lc48_oct + 48.16).abs() < 0.3 && lc48_pass.abs() < 0.01 && lc48_res > 0.5);
    assert!((lc12 + 12.30).abs() < 0.1);
    assert!((-49.5..-48.0).contains(&hc48), "{hc48}");
    assert!((ls_mid + 6.0).abs() < 0.1 && (-12.0..-11.5).contains(&ls_low) && ls_high.abs() < 0.05);
    assert!((hs - 3.0).abs() < 0.1);
    assert!(notch < -40.0);
    assert!((scaled - 3.0).abs() < 0.02);
    assert!((out + 6.0).abs() < 0.001);
}

#[test]
fn eq_eight_on_one_channel_leaves_the_other_alone() {
    use eq8::*;
    let bell = one_band(BELL, 1000.0, 6.0, 1.0);
    let with = |c: f32| {
        let mut p = bell.clone();
        p.push((CHANNEL, c));
        p
    };
    // Mid: a mono signal gets the bell, a pure side signal passes (to rounding).
    let mid_on_mid = eq8_gain(&with(3.0), 1000.0, false);
    let mid_on_side = eq8_gain(&with(3.0), 1000.0, true);
    let side_on_side = eq8_gain(&with(4.0), 1000.0, true);
    let side_on_mid = eq8_gain(&with(4.0), 1000.0, false);
    eprintln!("eq eight: mid {mid_on_mid:+.3} on mid, {mid_on_side:+.4} on side; side {side_on_side:+.3} on side, {side_on_mid:+.4} on mid");
    assert!((mid_on_mid - 6.0).abs() < 0.02 && mid_on_side.abs() < 1e-4);
    assert!((side_on_side - 6.0).abs() < 0.02 && side_on_mid.abs() < 1e-4);
    // Left: the right channel is untouched, bit for bit.
    let (l, r) = (noise(20_000, 0.5, 5), noise(20_000, 0.5, 6));
    let mut s = slot(DeviceKind::EqEight, &with(1.0));
    let (yl, yr) = run(s.dev.as_mut(), &l, Some(&r), &mut blocks(64), 120.0, 0.0);
    assert!(yr == r && yl != l);
    let mut s = slot(DeviceKind::EqEight, &with(2.0));
    let (yl, yr) = run(s.dev.as_mut(), &l, Some(&r), &mut blocks(64), 120.0, 0.0);
    assert!(yl == l && yr != r);
}

#[test]
fn utility_bass_mono_takes_the_side_out_below_its_frequency_only() {
    let n = SR as usize;
    // Left and right of a pure side (or mid) sine, through Bass Mono at 120 Hz; the level of
    // the side (or mid) signal that comes out, against what went in.
    let level = |f: f64, side: bool| {
        let x = sine(f, 0.5, n);
        let r: Vec<f32> = x.iter().map(|v| if side { -v } else { *v }).collect();
        let mut s = slot(DeviceKind::Utility, &[(6, 1.0), (7, 120.0)]);
        let (yl, yr) = run(s.dev.as_mut(), &x, Some(&r), &mut blocks(256), 120.0, 0.0);
        let part: Vec<f32> = yl.iter().zip(yr.iter()).map(|(l, r)| if side { 0.5 * (l - r) } else { 0.5 * (l + r) }).collect();
        db(tone(&part[n / 4..], f).0 / 0.5)
    };
    // Prediction: the side gets the Linkwitz-Riley high-pass, r^4 / (1 + r^4): at 40 Hz
    // (r = 1/3) -38.3 dB, at 1 kHz -0.002 dB; the mid gets an all-pass: 0 dB at both.
    let (s40, s1k, m40, m1k) = (level(40.0, true), level(1000.0, true), level(40.0, false), level(1000.0, false));
    eprintln!("bass mono 120 Hz: side {s40:.2} dB at 40 Hz, {s1k:.4} at 1 kHz; mid {m40:.4} at 40 Hz, {m1k:.4} at 1 kHz");
    assert!((s40 + 38.3).abs() < 0.3, "{s40}");
    assert!(s1k.abs() < 0.01 && m40.abs() < 0.01 && m1k.abs() < 0.01);
}

// ---- Multiband Dynamics --------------------------------------------------------------

use seqbeat_engine::devices::mbd;

/// Multiband Dynamics' gain at `f` in dB for a sine of amplitude `amp`, measured after
/// half a second.
fn mbd_gain(params: &[(usize, f32)], f: f64, amp: f32) -> f64 {
    let n = SR as usize;
    let x = sine(f, amp, n);
    let mut s = slot(DeviceKind::MultibandDynamics, params);
    let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
    db(tone(&y[n / 2..], f).0 / amp as f64)
}

/// Band `b` (0 low, 1 mid, 2 high), parameter `p`.
fn mb(b: usize, p: usize) -> usize {
    b * mbd::PER_BAND + p
}

#[test]
fn multiband_dynamics_is_flat_with_its_ratios_at_one_and_its_input_gains_move_a_band() {
    // Prediction: at 1:1 no band changes and the crossovers sum flat (as EQ Three's).
    for f in [30.0, 120.0, 1000.0, 2500.0, 8000.0, 20_000.0] {
        let g = mbd_gain(&[], f, 0.5);
        assert!(g.abs() < 0.01, "{f} Hz: {g} dB");
    }
    // Low input -3 dB: -3.0 at 30 Hz (a quarter of the 120 Hz split), nothing at 2 kHz.
    let low = mbd_gain(&[(mb(0, 1), -3.0)], 30.0, 0.5);
    let far = mbd_gain(&[(mb(0, 1), -3.0)], 2000.0, 0.5);
    eprintln!("multiband: low input -3 dB: {low:+.3} at 30 Hz, {far:+.4} at 2 kHz");
    assert!((low + 3.0).abs() < 0.05 && far.abs() < 0.01);
}

#[test]
fn multiband_dynamics_compresses_above_and_lifts_below_as_its_curve_says() {
    // High band from 1 kHz up; an 8 kHz sine of amplitude 0.5 has an RMS level of
    // -9.03 dB, 10.97 dB over a -20 dB threshold: at 4:1 it is pulled to 10.97 / 4 over
    // it, a gain of -8.23 dB; at Amount 50% the slope is 1 - 0.75 / 2 = 0.625: -4.11 dB.
    let base = |extra: &[(usize, f32)]| {
        let mut p = vec![(mbd::SPLIT_HIGH, 1000.0), (mbd::KNEE, 0.0), (mb(2, 2), -20.0), (mb(2, 3), 4.0)];
        p.extend_from_slice(extra);
        p
    };
    let hard = mbd_gain(&base(&[]), 8000.0, 0.5);
    let half = mbd_gain(&base(&[(mbd::AMOUNT, 0.5)]), 8000.0, 0.5);
    // A soft knee only changes levels within 3 dB of the threshold.
    let soft = mbd_gain(&base(&[(mbd::KNEE, 1.0)]), 8000.0, 0.5);
    // Peak sits above RMS, so it compresses more.
    let peak = mbd_gain(&base(&[(mbd::ENVELOPE, 1.0)]), 8000.0, 0.5);
    // Mid band from 100 Hz to 10 kHz; a 1 kHz sine at -30 dBFS (RMS -33.01 dB) is 13.01 dB
    // under a -20 dB threshold: at 2:1 below it is lifted halfway, +6.5 dB.
    let up = mbd_gain(&[(mbd::SPLIT_LOW, 100.0), (mbd::SPLIT_HIGH, 10_000.0), (mbd::KNEE, 0.0), (mb(1, 4), -20.0), (mb(1, 5), 2.0)], 1000.0, 0.031_622_8);
    eprintln!("multiband: 4:1 above {hard:+.3} dB, at Amount 50% {half:+.3}, soft knee {soft:+.3}, peak {peak:+.3}; 2:1 below {up:+.3}");
    assert!((hard + 8.23).abs() < 0.1, "{hard}");
    assert!((half + 4.11).abs() < 0.1, "{half}");
    assert!((soft - hard).abs() < 0.05, "{soft}");
    assert!(peak < hard - 0.5, "{peak}");
    assert!((up - 6.5).abs() < 0.1, "{up}");
    // The knee itself: at the threshold, half its width in, (slope - 1) x 6 / 8 = -0.5625 dB.
    let k = mbd::curve(-20.0, -20.0, 0.25, -80.0, 1.0, mbd::KNEE_DB);
    assert!((k + 0.5625).abs() < 1e-5, "{k}");
}

#[test]
fn multiband_upward_compression_gives_at_most_24_db() {
    // Mid band from 100 Hz to 10 kHz, below 0 dB at 100:1: a 1 kHz sine at -60 dBFS would
    // be lifted 63 dB (to -0.6 dB RMS); it gets +24.0. The curve itself has no cap.
    let up = mbd_gain(&[(mbd::SPLIT_LOW, 100.0), (mbd::SPLIT_HIGH, 10_000.0), (mbd::KNEE, 0.0), (mb(1, 4), 0.0), (mb(1, 5), 100.0)], 1000.0, 0.001);
    let raw = mbd::curve(-63.01, -10.0, 1.0, 0.0, 0.01, 0.0);
    eprintln!("multiband: upward gain {up:+.3} dB, the curve's {raw:+.2}");
    assert!((up - 24.0).abs() < 0.05, "{up}");
    assert!((raw - 62.38).abs() < 0.05, "{raw}");
}

// ---- Reverb ------------------------------------------------------------------------

/// The reverb's decay time (RT60) at Size `size`, with no damping: Schroeder's backward
/// integration of an impulse response, the -5 to -35 dB slope, times two.
fn reverb_rt60(size: f32) -> f64 {
    let n = SR as usize * 12;
    let mut x = vec![0.0f32; n];
    x[0] = 1.0;
    let mut s = slot(DeviceKind::Reverb, &[(0, size), (1, 0.0), (3, 0.0), (4, 1.0)]);
    let (y, _) = run(s.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
    let mut acc = 0.0f64;
    let mut edc: Vec<f64> = y.iter().rev().map(|&v| { acc += (v as f64).powi(2); acc }).collect();
    edc.reverse();
    let top = edc[0];
    let at = |dbv: f64| edc.iter().position(|&e| 10.0 * (e / top).log10() <= dbv).unwrap_or(n) as f64 / SR as f64;
    2.0 * (at(-35.0) - at(-5.0))
}

#[test]
fn reverb_size_sets_its_decay_as_the_import_assumes() {
    // Each comb loses 20 log10(g) dB per pass, g = 0.7 + 0.28 x Size, so RT60 = 60 x pass /
    // -20 log10(g). With the combs' mean pass (31.51 ms) the first measurement came out
    // 4.6% long at Sizes 0.486, 0 and 1 (1.270, 0.639, 11.20 s against 1.215, 0.61, 10.7):
    // the longest combs carry the tail. The import uses the measured pass, 33.0 ms;
    // predictions from it, at other Sizes: 0.4535 gives 1.20 s, 0.8101 gives 3.00 s.
    let (a, b) = (reverb_rt60(0.4535), reverb_rt60(0.8101));
    eprintln!("reverb rt60: size 0.4535 {a:.3} s, size 0.8101 {b:.3} s");
    assert!((a - 1.2).abs() < 0.04, "{a}");
    assert!((b - 3.0).abs() < 0.1, "{b}");
}

// ---- parameter smoothing & delay interpolation ------------------------------------

#[test]
fn live_parameter_changes_ramp_smoothly_without_step_jumps() {
    let block = 256;
    let dc = vec![0.5f32; block];

    // Compressor: makeup jump from 0 dB to +12 dB must ramp rather than step on sample 0.
    let mut comp = slot(DeviceKind::Compressor, &[(0, 0.0), (4, 0.0), (5, 1.0)]);
    let mut l = dc.clone();
    let mut r = dc.clone();
    let ctx = ProcessCtx::stopped(SR, 120.0);
    comp.dev.process(&[], &mut l, &mut r, &ctx);
    let before = l[block - 1];
    comp.set_param(4, 12.0);
    l.copy_from_slice(&dc);
    r.copy_from_slice(&dc);
    comp.dev.process(&[], &mut l, &mut r, &ctx);
    let first_step = (l[0] - before).abs();
    assert!(first_step < 0.05, "compressor makeup stepped by {first_step}");
    assert!(l[block - 1] > before + 0.1, "compressor makeup did not ramp up");

    // EqEight: Output jump from 0 dB to -12 dB must ramp rather than step on sample 0.
    let mut eq = slot(DeviceKind::EqEight, &[(eq8::OUTPUT, 0.0)]);
    l.copy_from_slice(&dc);
    r.copy_from_slice(&dc);
    eq.dev.process(&[], &mut l, &mut r, &ctx);
    let before = l[block - 1];
    eq.set_param(eq8::OUTPUT, -12.0);
    l.copy_from_slice(&dc);
    r.copy_from_slice(&dc);
    eq.dev.process(&[], &mut l, &mut r, &ctx);
    let first_step = (l[0] - before).abs();
    assert!(first_step < 0.02, "eq8 output stepped by {first_step}");
    assert!(l[block - 1] < before - 0.1, "eq8 output did not ramp down");

    // Delay: Mix jump from 0 to 1 on silence/signal must ramp rather than step.
    let mut del = slot(DeviceKind::Delay, &[(4, 0.0)]);
    l.copy_from_slice(&dc);
    r.copy_from_slice(&dc);
    del.dev.process(&[], &mut l, &mut r, &ctx);
    let before = l[block - 1];
    del.set_param(4, 1.0);
    l.copy_from_slice(&dc);
    r.copy_from_slice(&dc);
    del.dev.process(&[], &mut l, &mut r, &ctx);
    let first_step = (l[0] - before).abs();
    assert!(first_step < 0.02, "delay mix stepped by {first_step}");
    assert!(l[block - 1] < before - 0.1, "delay mix did not ramp down");

    // Reverb: Mix jump from 0 to 1 must ramp rather than step.
    let mut rev = slot(DeviceKind::Reverb, &[(4, 0.0)]);
    l.copy_from_slice(&dc);
    r.copy_from_slice(&dc);
    rev.dev.process(&[], &mut l, &mut r, &ctx);
    let before = l[block - 1];
    rev.set_param(4, 1.0);
    l.copy_from_slice(&dc);
    r.copy_from_slice(&dc);
    rev.dev.process(&[], &mut l, &mut r, &ctx);
    let first_step = (l[0] - before).abs();
    assert!(first_step < 0.02, "reverb mix stepped by {first_step}");
    assert!(l[block - 1] < before - 0.1, "reverb mix did not ramp down");
}

#[test]
fn eq8_defaults_remain_bit_exact_with_smoothing() {
    let x = noise(4096, 0.5, 42);
    let mut eq = slot(DeviceKind::EqEight, &[]);
    let (y, _) = run(eq.dev.as_mut(), &x, None, &mut blocks(128), 120.0, 0.0);
    let changed = y.iter().zip(&x).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
    assert_eq!(changed, 0, "eq8 default changed {changed} samples");
}

#[test]
fn compressor_new_matches_param_defaults() {
    use seqbeat_engine::devices::compressor;
    let x = vec![0.01f32; 4096];
    let mut raw = compressor::Compressor::new(SR);
    let mut from_slot = slot(DeviceKind::Compressor, &[]);
    let (yr, _) = run(&mut raw, &x, None, &mut blocks(256), 120.0, 0.0);
    let (ys, _) = run(from_slot.dev.as_mut(), &x, None, &mut blocks(256), 120.0, 0.0);
    let max_diff = yr.iter().zip(&ys).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
    assert!(max_diff < 1e-6, "Compressor::new diverged from PARAMS defaults by {max_diff}");
}
