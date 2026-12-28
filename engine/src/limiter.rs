//! The master limiter: a lookahead brickwall that keeps every output sample at or below
//! the ceiling without bending the waveform.
//!
//! For each incoming sample it works out the gain that sample needs (1 below the
//! ceiling), holds the lowest such gain over the lookahead window, lets the held gain rise
//! back with the release, and averages it over the lookahead window, so the gain falls in
//! a ramp as long as the lookahead instead of at once. The audio leaves delayed by the
//! lookahead. Every gain in the averaging window is at or below the gain the sample being
//! output needs (the hold window covers it), so their average is too: the ceiling holds
//! without an instant cut. A last instant cut stays behind it as a safety net and counts
//! when it acts, which it should not.
//!
//! The whole output is delayed by the lookahead, every track alike, so nothing moves
//! against anything else; only what is heard comes later by that much.
//!
//! In True Peak mode the needed gain comes from the true peak of the input (4x
//! interpolated, see [`TruePeak`]) instead of its samples, so the peaks between samples
//! are held at the ceiling too. The detector reads a peak [`TruePeak::DELAY`] samples
//! late, so the audio waits that much longer. A peak between two samples is charged to
//! the first, and the gain changes from one sample to the next, so the true peak of the
//! output can pass the ceiling by a little: 0.014 dB on the tests' dense, band-limited
//! input at +18 dB.

use crate::truepeak::TruePeak;

/// Lookahead choices, in milliseconds.
pub const LOOKAHEAD_MS: [f32; 3] = [1.5, 3.0, 6.0];
/// The longest lookahead, which sizes the buffers.
const MAX_LOOKAHEAD_S: f32 = 0.006;

pub struct MasterLimiter {
    sr: f32,
    /// Lookahead in samples, at least 1.
    look: usize,
    true_peak: bool,
    tp: [TruePeak; 2],
    /// Audio delay: the lookahead, plus the detector's delay in True Peak mode.
    dlen: usize,
    cap: usize,
    ceiling: f32,
    gain_in: f32,
    /// Release coefficient per sample. The release runs in f64: in f32 a one-pole stalls
    /// once its step is under half an ulp, which near 1 leaves the gain stuck about
    /// -0.001 dB below unity for good.
    rel: f64,
    /// Audio delay line, `dlen` long in use.
    delay: Box<[[f32; 2]]>,
    dpos: usize,
    /// Sliding minimum of the needed gain over `look + 1` samples: a ring of (sample
    /// number, gain) kept increasing in gain from front to back.
    q_n: Box<[u64]>,
    q_g: Box<[f32]>,
    q_head: usize,
    q_len: usize,
    n: u64,
    /// The held gain after the release.
    released: f64,
    /// Moving average of `released` over `look` samples.
    avg: Box<[f32]>,
    apos: usize,
    sum: f64,
    /// Samples the safety cut acted on.
    pub safety: u64,
}

impl MasterLimiter {
    pub fn new(sr: f32) -> Self {
        let cap = (MAX_LOOKAHEAD_S * sr.max(8000.0)).ceil() as usize + 2;
        let mut m = MasterLimiter {
            sr,
            look: 1,
            true_peak: false,
            tp: [TruePeak::new(), TruePeak::new()],
            dlen: 1,
            cap,
            ceiling: crate::engine::LIMIT,
            gain_in: 1.0,
            rel: 0.0,
            delay: vec![[0.0; 2]; cap + TruePeak::DELAY].into_boxed_slice(),
            dpos: 0,
            q_n: vec![0; cap + 1].into_boxed_slice(),
            q_g: vec![0.0; cap + 1].into_boxed_slice(),
            q_head: 0,
            q_len: 0,
            n: 0,
            released: 1.0,
            avg: vec![1.0; cap].into_boxed_slice(),
            apos: 0,
            sum: 0.0,
            safety: 0,
        };
        m.set_release(100.0);
        m.set_lookahead(3.0);
        m
    }

    /// Lookahead in milliseconds, up to 6. Starts the limiter over (a few ms of silence).
    pub fn set_lookahead(&mut self, ms: f32) {
        let ms = if ms.is_finite() { ms.clamp(0.1, MAX_LOOKAHEAD_S * 1000.0) } else { 3.0 };
        self.look = ((ms / 1000.0 * self.sr).round() as usize).clamp(1, self.cap - 2);
        self.reset();
    }

    pub fn lookahead_frames(&self) -> usize {
        self.look
    }

    /// How much later the output comes than the input.
    pub fn latency_frames(&self) -> usize {
        self.dlen
    }

    /// Limits the true peak (between samples) instead of the sample peak. A change starts
    /// the limiter over.
    pub fn set_true_peak(&mut self, on: bool) {
        if on != self.true_peak {
            self.true_peak = on;
            self.reset();
        }
    }

    pub fn true_peak(&self) -> bool {
        self.true_peak
    }

    pub fn set_release(&mut self, ms: f32) {
        let ms = if ms.is_finite() { ms.clamp(1.0, 5000.0) } else { 100.0 };
        self.rel = (-1.0 / (ms as f64 / 1000.0 * self.sr as f64)).exp();
    }

    /// Ceiling in dBFS, at most 0.
    pub fn set_ceiling(&mut self, db: f32) {
        let db = if db.is_finite() { db.clamp(-24.0, 0.0) } else { -0.3 };
        self.ceiling = 10f32.powf(db / 20.0);
    }

    /// Gain into the limiter in dB.
    pub fn set_gain(&mut self, db: f32) {
        let db = if db.is_finite() { db.clamp(-24.0, 24.0) } else { 0.0 };
        self.gain_in = 10f32.powf(db / 20.0);
    }

    pub fn reset(&mut self) {
        self.dlen = self.look + if self.true_peak { TruePeak::DELAY } else { 0 };
        self.tp[0].reset();
        self.tp[1].reset();
        self.delay.fill([0.0; 2]);
        self.dpos = 0;
        self.q_head = 0;
        self.q_len = 0;
        self.released = 1.0;
        self.avg.fill(1.0);
        self.apos = 0;
        self.sum = self.look as f64;
    }

    /// One stereo sample in, the sample from `latency_frames` samples ago out, limited. Returns
    /// the output and the gain applied to it.
    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32, f32) {
        let (l, r) = (l * self.gain_in, r * self.gain_in);
        let peak = if self.true_peak { self.tp[0].process(l).max(self.tp[1].process(r)) } else { l.abs().max(r.abs()) };
        let need = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };
        let need = if need.is_finite() { need } else { 0.0 };

        // Sliding minimum over this sample and the `look` before it.
        let qcap = self.q_g.len();
        while self.q_len > 0 {
            let back = (self.q_head + self.q_len - 1) % qcap;
            if self.q_g[back] >= need {
                self.q_len -= 1;
            } else {
                break;
            }
        }
        let back = (self.q_head + self.q_len) % qcap;
        self.q_n[back] = self.n;
        self.q_g[back] = need;
        self.q_len += 1;
        let oldest = self.n.saturating_sub(self.look as u64);
        while self.q_n[self.q_head] < oldest {
            self.q_head = (self.q_head + 1) % qcap;
            self.q_len -= 1;
        }
        let held = self.q_g[self.q_head] as f64;
        self.n += 1;

        // Down at once, back up with the release; never above what is held.
        self.released = if held < self.released { held } else { held + (self.released - held) * self.rel };

        // Average over the lookahead.
        let rel32 = self.released as f32;
        self.sum += rel32 as f64 - self.avg[self.apos] as f64;
        self.avg[self.apos] = rel32;
        self.apos = (self.apos + 1) % self.look;
        let g = (self.sum / self.look as f64).min(1.0) as f32;

        // The delayed sample.
        let [dl, dr] = self.delay[self.dpos];
        self.delay[self.dpos] = [l, r];
        self.dpos = (self.dpos + 1) % self.dlen;
        if self.apos == 0 {
            // Once per lookahead, the sum again from scratch, so rounding cannot build up.
            self.sum = self.avg[..self.look].iter().map(|&v| v as f64).sum();
        }
        let (mut a, mut b) = (dl * g, dr * g);
        let p = a.abs().max(b.abs());
        if p > self.ceiling {
            // Rounding of the average can leave a sample a few parts in 10^8 over; only a
            // larger overshoot means the lookahead failed.
            if p > self.ceiling * (1.0 + 1e-6) {
                self.safety += 1;
            }
            let k = self.ceiling / p;
            a *= k;
            b *= k;
            return (a, b, g * k);
        }
        (a, b, g)
    }
}
