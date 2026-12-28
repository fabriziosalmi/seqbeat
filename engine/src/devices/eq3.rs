//! EQ Three: a DJ three-band EQ. Two Linkwitz-Riley crossovers split the signal into
//! low, mid and high bands, each band has its gain, and the bands sum back. At 0 dB on all
//! three the sum is flat (an all-pass); at the bottom of a knob the band is killed. The
//! slope is 24 or 48 dB per octave, as Live's EQ Three.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Biquad, db_to_lin, tau_coef};

/// The bottom of a gain knob: the band is killed.
pub const KILL_DB: f32 = -70.0;

static SLOPES: [&std::ffi::CStr; 2] = [c"24 dB", c"48 dB"];

pub static PARAMS: [ParamInfo; 6] = [
    ParamInfo::new(c"Low", c"Gain", KILL_DB, 12.0, 0.0, Unit::Db),
    ParamInfo::new(c"Mid", c"Gain", KILL_DB, 12.0, 0.0, Unit::Db),
    ParamInfo::new(c"High", c"Gain", KILL_DB, 12.0, 0.0, Unit::Db),
    ParamInfo::new(c"Low Freq", c"Crossover", 40.0, 1000.0, 250.0, Unit::Hz).log(),
    ParamInfo::new(c"High Freq", c"Crossover", 1000.0, 12000.0, 2500.0, Unit::Hz).log(),
    ParamInfo::new(c"Slope", c"Crossover", 0.0, 1.0, 0.0, Unit::Choice).choices(&SLOPES),
];

/// Butterworth section Qs: a Linkwitz-Riley filter is a Butterworth filter twice. LR4 is
/// two 2nd-order sections at Q 0.7071; LR8 is the 4th-order pair (0.5412, 1.3066) twice.
const Q_LR4: [f32; 4] = [std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2, 0.0, 0.0];
const Q_LR8: [f32; 4] = [0.541_196_1, 1.306_563, 0.541_196_1, 1.306_563];

#[derive(Clone, Copy)]
enum Pass {
    Low,
    High,
}

/// A Linkwitz-Riley low-pass or high-pass of 2 or 4 biquad sections.
#[derive(Clone, Copy, Default)]
struct Lr {
    s: [Biquad; 4],
    n: usize,
}

impl Lr {
    fn set(&mut self, pass: Pass, f: f32, steep: bool, sr: f32) {
        let q = if steep { Q_LR8 } else { Q_LR4 };
        self.n = if steep { 4 } else { 2 };
        for (b, &q) in self.s.iter_mut().zip(q.iter()).take(self.n) {
            match pass {
                Pass::High => b.highpass(f, q, sr),
                Pass::Low => b.lowpass(f, q, sr),
            }
        }
    }

    #[inline]
    fn tick(&mut self, mut x: f32) -> f32 {
        for b in &mut self.s[..self.n] {
            x = b.tick(x);
        }
        x
    }
}

/// One channel: the low split, the high split of what is above it, and the same high
/// split on the low band (low-pass plus high-pass, an all-pass) so the low band gets the
/// phase shift the mid and high bands got and the three sum flat.
#[derive(Clone, Copy, Default)]
struct Channel {
    lo_lp: Lr,
    lo_hp: Lr,
    hi_lp: Lr,
    hi_hp: Lr,
    ap_lp: Lr,
    ap_hp: Lr,
}

pub struct Eq3 {
    sr: f32,
    v: [f32; 6],
    ch: [Channel; 2],
    dirty: bool,
    /// Band gains now and their targets; they glide over about 5 ms so a kill does not click.
    g: [f32; 3],
    target: [f32; 3],
    k: f32,
}

fn gain(db: f32) -> f32 {
    if db <= KILL_DB { 0.0 } else { db_to_lin(db) }
}

impl Eq3 {
    pub fn new(sr: f32) -> Self {
        Eq3 {
            sr,
            v: [0.0, 0.0, 0.0, 250.0, 2500.0, 0.0],
            ch: [Channel::default(); 2],
            dirty: true,
            g: [1.0; 3],
            target: [1.0; 3],
            k: tau_coef(0.005, sr),
        }
    }

    fn update(&mut self) {
        let (lf, hf, steep) = (self.v[3], self.v[4], self.v[5] >= 0.5);
        for c in &mut self.ch {
            c.lo_lp.set(Pass::Low, lf, steep, self.sr);
            c.lo_hp.set(Pass::High, lf, steep, self.sr);
            c.hi_lp.set(Pass::Low, hf, steep, self.sr);
            c.hi_hp.set(Pass::High, hf, steep, self.sr);
            c.ap_lp.set(Pass::Low, hf, steep, self.sr);
            c.ap_hp.set(Pass::High, hf, steep, self.sr);
        }
        self.dirty = false;
    }
}

impl Device for Eq3 {
    fn set_param(&mut self, index: usize, value: f32) {
        match index {
            0..=2 => {
                self.v[index] = value;
                self.target[index] = gain(value);
            }
            3..=5 => {
                // A new slope changes the number of sections: start them from rest.
                if index == 5 && (value >= 0.5) != (self.v[5] >= 0.5) {
                    self.ch = [Channel::default(); 2];
                }
                self.v[index] = value;
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        if self.dirty {
            self.update();
        }
        let (g0, k, target) = (self.g, self.k, self.target);
        let mut g = g0;
        for (buf, c) in [left, right].into_iter().zip(self.ch.iter_mut()) {
            g = g0;
            for x in buf.iter_mut() {
                for (gi, t) in g.iter_mut().zip(target.iter()) {
                    *gi = t + (*gi - t) * k;
                }
                let low = c.lo_lp.tick(*x);
                let rest = c.lo_hp.tick(*x);
                let mid = c.hi_lp.tick(rest);
                let high = c.hi_hp.tick(rest);
                let low = c.ap_lp.tick(low) + c.ap_hp.tick(low);
                *x = g[0] * low + g[1] * mid + g[2] * high;
            }
        }
        // Snap when there, so a steady setting is exact.
        for (gi, t) in g.iter_mut().zip(target.iter()) {
            if (*gi - t).abs() < 1e-6 {
                *gi = *t;
            }
        }
        self.g = g;
    }
}
