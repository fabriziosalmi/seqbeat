//! The master limiter on its own: the ceiling, transparency, the gain ramp, release and
//! lookahead.

use seqbeat_engine::limiter::MasterLimiter;

const SR: f32 = 48_000.0;
const CEIL: f32 = 0.966_051; // -0.3 dBFS, the default

fn lcg(seed: &mut u64) -> f32 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((*seed >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
}

/// Runs a mono input through both channels; returns the left output and the gains.
fn run(m: &mut MasterLimiter, input: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let mut out = Vec::with_capacity(input.len());
    let mut gains = Vec::with_capacity(input.len());
    for &x in input {
        let (l, _r, g) = m.tick(x, x);
        out.push(l);
        gains.push(g);
    }
    (out, gains)
}

#[test]
fn under_heavy_overload_no_sample_passes_the_ceiling_and_the_safety_cut_never_acts() {
    // Prediction: peak <= ceiling at every lookahead, safety 0.
    for &ms in &[1.5f32, 3.0, 6.0] {
        let mut m = MasterLimiter::new(SR);
        m.set_lookahead(ms);
        let mut seed = 7u64;
        let mut l = Vec::new();
        let mut r = Vec::new();
        for n in 0..(SR as usize * 3) {
            // Noise up to +18 dB, a bass sine, and bursts that come and go each 20 ms.
            let burst = if (n / 960) % 3 == 0 { 6.0 } else { 0.3 };
            let s = (n as f32 * 55.0 * std::f32::consts::TAU / SR).sin();
            l.push(lcg(&mut seed) * burst + s * 2.0);
            r.push(lcg(&mut seed) * burst * 0.5 - s);
        }
        let mut peak = 0f32;
        for (a, b) in l.iter().zip(&r) {
            let (x, y, _) = m.tick(*a, *b);
            peak = peak.max(x.abs()).max(y.abs());
        }
        println!("lookahead {ms} ms: peak {peak} ({:.4} dBFS), safety {}", 20.0 * peak.log10(), m.safety);
        assert!(peak <= CEIL, "peak {peak}");
        assert!(peak > CEIL * 0.99, "the limiter should be working at the ceiling, peak {peak}");
        assert_eq!(m.safety, 0, "the lookahead missed {} samples", m.safety);
    }
}

#[test]
fn below_the_ceiling_the_output_is_the_input_exactly_one_lookahead_later() {
    // Prediction: 0 samples differ, delay exactly 144 frames at 3 ms.
    let mut m = MasterLimiter::new(SR);
    let look = m.lookahead_frames();
    assert_eq!(look, 144);
    let mut seed = 3u64;
    let input: Vec<f32> = (0..48_000).map(|_| lcg(&mut seed) * 0.95).collect();
    let (out, gains) = run(&mut m, &input);
    assert!(out[..look].iter().all(|&x| x == 0.0));
    let bad = out[look..].iter().zip(&input).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
    assert_eq!(bad, 0, "{bad} samples changed");
    assert!(gains.iter().all(|&g| g == 1.0));
}

#[test]
fn the_gain_falls_in_a_ramp_as_long_as_the_lookahead_and_reaches_the_level_on_time() {
    // A step from 0.5 to 2 x ceiling. Prediction: the gain goes from 1 to 0.5 in 144 equal
    // steps of 0.5 / 144 = 0.00347, the last one on the first loud sample out.
    let mut m = MasterLimiter::new(SR);
    let look = m.lookahead_frames();
    let step_at = 10_000;
    let input: Vec<f32> = (0..20_000).map(|n| if n < step_at { 0.5 } else { 2.0 * CEIL }).collect();
    let (out, gains) = run(&mut m, &input);
    let max_step = gains.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
    let first_down = gains.iter().position(|&g| g < 1.0).unwrap();
    let loud_out = step_at + look;
    println!(
        "max gain step {max_step:.6}, ramp starts at output {first_down} (loud sample out at {loud_out}), gain there {}",
        gains[loud_out]
    );
    assert!(max_step <= 0.5 / look as f32 * 1.001, "the gain jumps by {max_step}");
    // The loud sample enters the window when it comes in, a lookahead before it is out; the
    // 144th low gain fills the window on the sample just before it.
    assert_eq!(first_down, loud_out - look, "the ramp starts one lookahead early");
    assert!((gains[loud_out - 1] - 0.5).abs() < 1e-5, "gain {} before the loud sample", gains[loud_out - 1]);
    assert!((gains[loud_out] - 0.5).abs() < 1e-5, "gain {} on the loud sample", gains[loud_out]);
    assert!(out.iter().all(|&x| x.abs() <= CEIL));
}

#[test]
fn the_gain_comes_back_with_the_release() {
    // 0.2 s at 2 x ceiling (gain 0.5), then quiet. Release 100 ms. Prediction, from the
    // exponential: back to -1 dB (0.891) after 100 ms x ln(0.5 / 0.109) = 152.3 ms, plus
    // half the averaging window (1.5 ms): about 153.8 ms after the first quiet sample is out.
    let mut m = MasterLimiter::new(SR);
    m.set_release(100.0);
    let look = m.lookahead_frames();
    let quiet_at = 9_600;
    // 2.5 s: 0.5 x e^(-t / 100 ms) is under half an f32 step of 1 after 1.66 s.
    let input: Vec<f32> = (0..120_000).map(|n| if n < quiet_at { 2.0 * CEIL } else { 0.1 }).collect();
    let (_, gains) = run(&mut m, &input);
    let first_quiet_out = quiet_at + look;
    let back = gains[first_quiet_out..].iter().position(|&g| g >= 10f32.powf(-1.0 / 20.0)).unwrap();
    let ms = back as f32 / SR * 1000.0;
    println!("back to -1 dB {ms:.2} ms after the first quiet sample is out");
    assert!((ms - 153.8).abs() < 0.5, "{ms} ms");
    // And all the way: the gain reaches exactly 1 again, so the limiter goes transparent.
    assert_eq!(*gains.last().unwrap(), 1.0);
}

#[test]
fn the_lookahead_sets_the_delay() {
    // Prediction: 72, 144, 288 frames at 48 kHz.
    for (ms, frames) in [(1.5f32, 72usize), (3.0, 144), (6.0, 288)] {
        let mut m = MasterLimiter::new(SR);
        m.set_lookahead(ms);
        assert_eq!(m.lookahead_frames(), frames);
        let mut input = vec![0.0f32; 1000];
        input[10] = 0.5;
        let (out, _) = run(&mut m, &input);
        assert_eq!(out.iter().position(|&x| x != 0.0), Some(10 + frames), "{ms} ms");
        assert_eq!(out[10 + frames], 0.5);
    }
}

#[test]
fn the_input_gain_and_the_ceiling_move_the_level() {
    // +6 dB on a 0.25 sine: 0.4988 peak, untouched. Ceiling -6 dB on a 0.9 sine: 0.5012.
    let mut m = MasterLimiter::new(SR);
    m.set_gain(6.0);
    let input: Vec<f32> = (0..9600).map(|n| 0.25 * (n as f32 * 0.05).sin()).collect();
    let (out, _) = run(&mut m, &input);
    let peak = out.iter().fold(0f32, |a, x| a.max(x.abs()));
    assert!((peak - 0.25 * 10f32.powf(0.3)).abs() < 1e-3, "peak {peak}");
    let mut m = MasterLimiter::new(SR);
    m.set_ceiling(-6.0);
    let input: Vec<f32> = (0..9600).map(|n| 0.9 * (n as f32 * 0.05).sin()).collect();
    let (out, _) = run(&mut m, &input);
    let peak = out.iter().fold(0f32, |a, x| a.max(x.abs()));
    assert!(peak <= 10f32.powf(-0.3) && peak > 10f32.powf(-0.3) * 0.99, "peak {peak}");
    assert_eq!(m.safety, 0);
}

// ---- true peak ---------------------------------------------------------------

use seqbeat_engine::truepeak::TruePeak;

/// Reference true peak: 16x windowed-sinc interpolation, 2 x 48 taps per phase, Kaiser
/// beta 12 (OldSchoolBox's tests/TruePeakRef.h).
struct Ref16 {
    coeffs: Vec<[f64; 96]>,
}

impl Ref16 {
    const H: i64 = 48;
    const P: usize = 16;

    fn new() -> Self {
        let i0 = |x: f64| {
            let (mut s, mut t) = (1.0, 1.0);
            for k in 1..60 {
                let q = x / (2.0 * k as f64);
                t *= q * q;
                s += t;
            }
            s
        };
        let beta = 12.0;
        let i0b = i0(beta);
        let coeffs = (0..Self::P)
            .map(|p| {
                let mut c = [0f64; 96];
                for m in -Self::H + 1..=Self::H {
                    let t = m as f64 - p as f64 / Self::P as f64;
                    let sinc = if t.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
                    let r = t / Self::H as f64;
                    let w = if r.abs() <= 1.0 { i0(beta * (1.0 - r * r).sqrt()) / i0b } else { 0.0 };
                    c[(m + Self::H - 1) as usize] = sinc * w;
                }
                c
            })
            .collect();
        Ref16 { coeffs }
    }

    /// The largest magnitude of the band-limited signal on [from, to).
    fn peak(&self, x: &[f32], from: usize, to: usize) -> f64 {
        let mut pk = 0f64;
        for i in from.max(Self::H as usize)..to.min(x.len() - Self::H as usize) {
            for c in &self.coeffs {
                let mut y = 0.0;
                for (k, &cv) in c.iter().enumerate() {
                    y += cv * x[i + k + 1 - Self::H as usize] as f64;
                }
                pk = pk.max(y.abs());
            }
        }
        pk
    }
}

fn db(x: f64) -> f64 {
    20.0 * x.log10()
}

/// A sum of sines below 20 kHz with random frequencies and phases: band-limited by
/// construction. Normalised to a sample peak of 1.
fn band_limited(n: usize, seed: u64) -> Vec<f32> {
    let mut s = seed;
    let tones: Vec<(f64, f64)> = (0..30)
        .map(|_| ((lcg(&mut s) as f64 * 0.5 + 0.5) * 19_950.0 + 50.0, lcg(&mut s) as f64 * 3.2))
        .collect();
    let mut v: Vec<f64> = (0..n)
        .map(|i| tones.iter().map(|&(f, ph)| (std::f64::consts::TAU * f * i as f64 / SR as f64 + ph).sin()).sum())
        .collect();
    let m = v.iter().fold(0f64, |a, x| a.max(x.abs()));
    v.iter_mut().for_each(|x| *x /= m);
    v.into_iter().map(|x| x as f32).collect()
}

#[test]
fn the_true_peak_detector_reads_sines_up_to_20_khz_within_a_twentieth_of_a_db() {
    // Prediction: within 0.05 dB of the amplitude, also at 12 kHz with 45 degrees of phase,
    // where the samples alone read 3.01 dB low.
    let mut worst = 0f64;
    for &f in &[997.0f64, 5_000.0, 10_000.0, 12_000.0, 15_000.0, 19_000.0, 20_000.0] {
        let mut tp = TruePeak::new();
        let mut pk = 0f32;
        let mut sp = 0f32;
        for i in 0..9600 {
            let x = (0.5 * (std::f64::consts::TAU * f * i as f64 / SR as f64 + std::f64::consts::FRAC_PI_4).sin()) as f32;
            let p = tp.process(x);
            if i > 200 {
                pk = pk.max(p);
                sp = sp.max(x.abs());
            }
        }
        let err = db(pk as f64 / 0.5);
        println!("{f} Hz: true peak {err:+.4} dB, sample peak {:+.3} dB", db(sp as f64 / 0.5));
        worst = worst.max(err.abs());
    }
    assert!(worst < 0.05, "worst error {worst} dB");
}

#[test]
fn in_true_peak_mode_the_peaks_between_samples_stay_at_the_ceiling() {
    // A 12 kHz sine with 45 degrees of phase whose samples sit just under the ceiling: its
    // true peak is 3.0 dB over. Prediction: Standard mode passes it untouched (+3.0 dB over
    // the ceiling between samples); True Peak mode brings it to the ceiling (within 0.05 dB).
    let reference = Ref16::new();
    let a = CEIL as f64 * 0.999 / std::f64::consts::FRAC_1_SQRT_2;
    let input: Vec<f32> = (0..24_000)
        .map(|i| (a * (std::f64::consts::TAU * 12_000.0 * i as f64 / SR as f64 + std::f64::consts::FRAC_PI_4).sin()) as f32)
        .collect();
    let mut over = [0f64; 2];
    for (k, tp) in [false, true].into_iter().enumerate() {
        let mut m = MasterLimiter::new(SR);
        m.set_true_peak(tp);
        let (out, _) = run(&mut m, &input);
        over[k] = db(reference.peak(&out, 4_800, out.len()) / CEIL as f64);
        println!("true peak {tp}: true peak of the output {:+.3} dB over the ceiling", over[k]);
    }
    assert!((over[0] - 3.0).abs() < 0.05, "standard {}", over[0]);
    assert!(over[1] < 0.05 && over[1] > -0.2, "true peak {}", over[1]);
}

#[test]
fn in_true_peak_mode_dense_music_up_to_18_db_over_keeps_its_true_peak_at_the_ceiling() {
    // Band-limited tones in bursts from -6 to +18 dB over the ceiling. Prediction: the true
    // peak of the output (16x reference) is at most 0.1 dB over the ceiling, and the safety
    // cut never acts; the same input in Standard mode goes about 1 to 3 dB over between
    // samples.
    let reference = Ref16::new();
    let base = band_limited(48_000, 11);
    let input: Vec<f32> = base
        .iter()
        .enumerate()
        .map(|(i, &x)| x * CEIL * [0.5f32, 2.0, 8.0, 1.2][(i / 4_800) % 4])
        .collect();
    let mut overs = Vec::new();
    for tp in [false, true] {
        let mut m = MasterLimiter::new(SR);
        m.set_true_peak(tp);
        let (out, _) = run(&mut m, &input);
        let over = db(reference.peak(&out, 2_400, out.len()) / CEIL as f64);
        println!("true peak {tp}: output true peak {over:+.3} dB over the ceiling, safety {}", m.safety);
        assert_eq!(m.safety, 0);
        overs.push(over);
    }
    assert!(overs[0] > 0.5, "standard mode should go over between samples: {}", overs[0]);
    assert!(overs[1] <= 0.1, "true peak mode {} dB over", overs[1]);
}

#[test]
fn in_true_peak_mode_the_limiter_is_still_transparent_and_33_frames_later() {
    // Prediction: latency 72 + 33, 144 + 33, 288 + 33; below the ceiling (true peak under
    // it) the output is the input bit for bit.
    for (ms, frames) in [(1.5f32, 105usize), (3.0, 177), (6.0, 321)] {
        let mut m = MasterLimiter::new(SR);
        m.set_lookahead(ms);
        m.set_true_peak(true);
        assert_eq!(m.latency_frames(), frames);
        let input: Vec<f32> = band_limited(9_600, 5).iter().map(|x| x * 0.5).collect();
        let (out, gains) = run(&mut m, &input);
        assert!(out[..frames].iter().all(|&x| x == 0.0));
        let bad = out[frames..].iter().zip(&input).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
        assert_eq!(bad, 0, "{ms} ms: {bad} samples changed");
        assert!(gains.iter().all(|&g| g == 1.0));
    }
}
