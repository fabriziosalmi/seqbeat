//! Streaming true-peak detector (ITU-R BS.1770 Annex 2 method: a 4x oversampled peak),
//! ported from OldSchoolBox's `src/core/TruePeak.h` (MIT, same author).
//!
//! Each input sample yields the largest magnitude of the band-limited signal around the
//! sample that entered `HALF` samples earlier: the sample itself, the three 4x interpolated
//! points after it (polyphase windowed-sinc FIR, Kaiser window, `2 * HALF` taps per phase,
//! each phase normalised to unity DC gain), and a parabolic refinement of every local
//! maximum of the 4x sequence, which removes most of the under-read of a bare 4x grid. A
//! vertex between the last 4x point of a sample and the next sample is reported one call
//! later, so a peak is fully read [`TruePeak::DELAY`] samples after it enters.
//!
//! The input is kept twice in a linear buffer so the filter window is contiguous, and each
//! phase sums in eight fixed lanes, so the result is the same on every build. Fixed-size
//! state: no allocation after `new`.

const HALF: usize = 32;
const TAPS: usize = 2 * HALF;
const LANES: usize = 8;
const BETA: f64 = 6.0;

pub struct TruePeak {
    coeffs: Box<[[f32; TAPS]; 3]>,
    buf: Box<[f32; 2 * TAPS]>,
    pos: usize,
    prev2: f64,
    prev1: f64,
}

impl Default for TruePeak {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeak {
    /// Input samples until a peak is fully read.
    pub const DELAY: usize = HALF + 1;

    pub fn new() -> Self {
        let i0b = bessel_i0(BETA);
        let mut coeffs = Box::new([[0f32; TAPS]; 3]);
        for p in 1..4 {
            let mut tmp = [0f64; TAPS];
            let mut sum = 0.0;
            for (k, c) in tmp.iter_mut().enumerate() {
                // Tap k multiplies x[n - HALF + 1 + k]; the interpolated point sits at n + p / 4.
                let t = (k as f64 - HALF as f64 + 1.0) - p as f64 / 4.0;
                let sinc = if t.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
                let r = t / HALF as f64;
                let w = if r.abs() <= 1.0 { bessel_i0(BETA * (1.0 - r * r).sqrt()) / i0b } else { 0.0 };
                *c = sinc * w;
                sum += sinc * w;
            }
            for k in 0..TAPS {
                coeffs[p - 1][k] = (tmp[k] / sum) as f32;
            }
        }
        TruePeak { coeffs, buf: Box::new([0.0; 2 * TAPS]), pos: 0, prev2: 0.0, prev1: 0.0 }
    }

    pub fn reset(&mut self) {
        self.buf.fill(0.0);
        self.pos = 0;
        self.prev2 = 0.0;
        self.prev1 = 0.0;
    }

    /// Pushes one input sample; returns the true-peak magnitude around the sample
    /// [`TruePeak::DELAY`] samples back.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.buf[self.pos] = x;
        self.buf[self.pos + TAPS] = x;
        self.pos = if self.pos + 1 == TAPS { 0 } else { self.pos + 1 };
        // Window w[0 .. TAPS] = x[n - HALF + 1 ..= n + HALF] around the centre n = newest - HALF.
        let w: &[f32; TAPS] = self.buf[self.pos..self.pos + TAPS].try_into().unwrap();
        let mut acc = [[0f32; LANES]; 3];
        for k in (0..TAPS).step_by(LANES) {
            for l in 0..LANES {
                let v = w[k + l];
                acc[0][l] += self.coeffs[0][k + l] * v;
                acc[1][l] += self.coeffs[1][k + l] * v;
                acc[2][l] += self.coeffs[2][k + l] * v;
            }
        }
        let mut pk = self.push(w[HALF - 1] as f64);
        for a in &acc {
            let y = ((a[0] + a[1]) + (a[2] + a[3])) + ((a[4] + a[5]) + (a[6] + a[7]));
            pk = pk.max(self.push(y as f64));
        }
        pk as f32
    }

    /// Appends one 4x point; returns its magnitude, or the refined vertex if the previous
    /// point turned out to be a local extremum.
    #[inline]
    fn push(&mut self, v: f64) -> f64 {
        let mut pk = v.abs();
        let (a, b, c) = (self.prev2, self.prev1, v);
        let s = if b >= 0.0 { 1.0 } else { -1.0 };
        let (sa, sb, sc) = (s * a, s * b, s * c);
        let curv = 2.0 * sb - sa - sc;
        if sb >= sa && sb >= sc && curv > 1e-12 {
            pk = pk.max(sb + (sa - sc) * (sa - sc) / (8.0 * curv));
        }
        self.prev2 = self.prev1;
        self.prev1 = v;
        pk
    }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut s, mut t) = (1.0, 1.0);
    for k in 1..40 {
        let q = x / (2.0 * k as f64);
        t *= q * q;
        s += t;
    }
    s
}
