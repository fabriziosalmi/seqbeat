//! Band-limited reading of a sample between its frames.
//!
//! A clip that plays its file at another rate than its own (a 44.1 kHz file on a
//! 48 kHz engine, a clip re-pitched by warp markers) reads it at fractional positions.
//! The value there is a weighted sum of the frames around it: a sinc kernel, Kaiser
//! windowed, [`HALF`] frames on each side, its cutoff at the file's Nyquist frequency.
//! When the clip plays faster than its file the cutoff follows the output's Nyquist
//! frequency down, so tones pushed above it are removed instead of folded back; the
//! kernel widens with it up to [`MAX_SPEED`] (past that the cutoff stays put).
//!
//! At its own speed and on a whole frame the kernel is 1 there and 0 on every other
//! frame, so the frame comes out unchanged. The weights are normalized to sum to 1,
//! and summed in f64.

use std::f64::consts::PI;
use std::sync::LazyLock;

/// Frames on each side of the read position at a speed up to 1.
pub const HALF: usize = 32;
/// Speed up to which the kernel widens to follow the output's Nyquist frequency.
pub const MAX_SPEED: f64 = 8.0;
/// Most frames a read can touch on either side of the position: a head must hold this
/// many frames before the first frame a clip plays.
pub const REACH: usize = HALF * MAX_SPEED as usize + 1;
/// Most frames one read uses.
pub const MAX_TAPS: usize = 2 * REACH;

/// Kernel points per frame of distance, interpolated linearly in between.
const PHASES: usize = 512;
/// Kaiser window shape: about 80 dB of stopband rejection.
const BETA: f64 = 8.0;

static TABLE: LazyLock<Box<[f32]>> = LazyLock::new(build);

/// Modified Bessel function of the first kind, order 0.
fn i0(x: f64) -> f64 {
    let q = x * x / 4.0;
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..100 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

fn build() -> Box<[f32]> {
    let n = HALF * PHASES;
    (0..n + 2)
        .map(|i| {
            // Exactly 1 at 0 and 0 on every other whole frame.
            if i % PHASES == 0 {
                return if i == 0 { 1.0 } else { 0.0 };
            }
            let t = i as f64 / PHASES as f64;
            if t >= HALF as f64 {
                return 0.0;
            }
            let x = t / HALF as f64;
            ((PI * t).sin() / (PI * t) * i0(BETA * (1.0 - x * x).sqrt()) / i0(BETA)) as f32
        })
        .collect()
}

/// Builds the kernel table. Called when an engine is made, so the audio thread never
/// builds it.
pub fn prepare() {
    LazyLock::force(&TABLE);
}

/// The frames a read at `pos` for a clip at `speed` (file frames per output frame)
/// uses, `first` to `first + n`, and the kernel scale.
#[inline]
pub fn taps(pos: f64, speed: f64) -> (i64, usize, f64) {
    let speed = if speed.is_finite() { speed.abs() } else { 1.0 };
    let s = 1.0 / speed.clamp(1.0, MAX_SPEED);
    let w = HALF as f64 / s;
    let first = (pos - w).floor() as i64 + 1;
    let last = (pos + w).ceil() as i64 - 1;
    (first, (last - first + 1).clamp(0, MAX_TAPS as i64) as usize, s)
}

/// The value at `pos` from frames `first..first + l.len()` (a subset of what [`taps`]
/// gave, where the file ends), with kernel scale `s`.
#[inline]
pub fn sum(pos: f64, first: i64, s: f64, l: &[f32], r: &[f32]) -> (f32, f32) {
    let t: &[f32] = &TABLE;
    let step = s * PHASES as f64;
    let top = t.len() - 2;
    let (mut al, mut ar, mut sh) = (0.0f64, 0.0f64, 0.0f64);
    for (j, (&a, &b)) in l.iter().zip(r).enumerate() {
        let u = ((first + j as i64) as f64 - pos).abs() * step;
        let i = (u as usize).min(top);
        let fr = (u - i as f64) as f32;
        let h = (t[i] + (t[i + 1] - t[i]) * fr) as f64;
        sh += h;
        al += h * a as f64;
        ar += h * b as f64;
    }
    if sh.abs() < 1e-6 {
        return (0.0, 0.0);
    }
    ((al / sh) as f32, (ar / sh) as f32)
}
