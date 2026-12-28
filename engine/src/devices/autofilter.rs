//! Auto Filter: a resonant filter whose cutoff moves with an envelope follower and an LFO.
//! The LFO runs free in Hz or locked to the song: synced, its phase comes from the song
//! position, so it lands the same way on every bar and after a move of the song position.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Svf, tau_coef};

pub static TYPES: [&std::ffi::CStr; 4] = [c"Low Pass", c"Band Pass", c"High Pass", c"Notch"];
pub static SHAPES: [&std::ffi::CStr; 6] = [c"Sine", c"Triangle", c"Saw Up", c"Saw Down", c"Square", c"Random"];
pub static SYNC: [&std::ffi::CStr; 2] = [c"Hz", c"Tempo"];
pub static RATES: [&std::ffi::CStr; 8] = [c"1/16", c"1/8", c"1/4", c"1/2", c"1 bar", c"2 bars", c"4 bars", c"8 bars"];
/// Length of each synced rate, in quarter notes.
pub const RATE_QUARTERS: [f64; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];

pub static PARAMS: [ParamInfo; 13] = [
    ParamInfo::new(c"Type", c"Filter", 0.0, 3.0, 0.0, Unit::Choice).choices(&TYPES),
    ParamInfo::new(c"Cutoff", c"Filter", 20.0, 20_000.0, 1000.0, Unit::Hz).log(),
    ParamInfo::new(c"Resonance", c"Filter", 0.0, 1.0, 0.3, Unit::Percent),
    ParamInfo::new(c"Env Amount", c"Envelope", -1.0, 1.0, 0.0, Unit::Percent),
    ParamInfo::new(c"Attack", c"Envelope", 0.1, 100.0, 5.0, Unit::Ms).log(),
    ParamInfo::new(c"Release", c"Envelope", 10.0, 1000.0, 150.0, Unit::Ms).log(),
    ParamInfo::new(c"LFO Amount", c"LFO", 0.0, 1.0, 0.0, Unit::Percent),
    ParamInfo::new(c"Shape", c"LFO", 0.0, 5.0, 0.0, Unit::Choice).choices(&SHAPES),
    ParamInfo::new(c"Sync", c"LFO", 0.0, 1.0, 1.0, Unit::Choice).choices(&SYNC),
    ParamInfo::new(c"Rate", c"LFO", 0.01, 40.0, 1.0, Unit::Hz).log(),
    ParamInfo::new(c"Sync Rate", c"LFO", 0.0, 7.0, 2.0, Unit::Choice).choices(&RATES),
    ParamInfo::new(c"Stereo", c"LFO", 0.0, 180.0, 0.0, Unit::Degrees),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 1.0, Unit::Percent),
];

/// Env Amount at 100% moves the cutoff by this many octaves at full level.
pub const ENV_OCTAVES: f32 = 4.0;
/// LFO Amount at 100% moves the cutoff this many octaves up and down.
pub const LFO_OCTAVES: f32 = 3.0;
/// The cutoff is recomputed every SUB samples.
const SUB: usize = 8;

/// The LFO's value, -1..1, at `phase` (0..1) for the shapes other than Random.
#[inline]
pub fn lfo(shape: u8, phase: f64) -> f32 {
    let p = phase as f32;
    match shape {
        0 => (p * std::f32::consts::TAU).sin(),
        // Rising through 0 at phase 0, like the sine.
        1 => 1.0 - 4.0 * ((p + 0.25).fract() - 0.5).abs(),
        2 => 2.0 * p - 1.0,
        3 => 1.0 - 2.0 * p,
        _ => {
            if p < 0.5 { 1.0 } else { -1.0 }
        }
    }
}

/// The Random shape's value, -1..1, for cycle `n` on channel `c`: a hash of the cycle, so
/// a synced LFO plays the same values on the same bars every time.
#[inline]
pub fn random(n: i64, c: usize) -> f32 {
    let mut x = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (c as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
    x ^= x >> 31;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 29;
    (x >> 40) as f32 / 8_388_608.0 - 1.0
}

pub struct AutoFilter {
    sr: f32,
    kind: u8,
    cutoff: f32,
    cutoff_cur: f32,
    res: f32,
    env_amt: f32,
    att: f32,
    rel: f32,
    lfo_amt: f32,
    shape: u8,
    sync: bool,
    hz: f32,
    quarters: f64,
    stereo: f64,
    mix: f32,
    env: f32,
    /// Free-running phase, 0..1, used when not synced or not playing.
    phase: f64,
    /// Samples until the cutoff is next recomputed.
    countdown: usize,
    /// Whole cycles the free-running phase has made.
    turns: i64,
    svf: [Svf; 2],
}

impl AutoFilter {
    pub fn new(sr: f32) -> Self {
        AutoFilter {
            sr,
            kind: 0,
            cutoff: 1000.0,
            cutoff_cur: 1000.0,
            res: 0.3,
            env_amt: 0.0,
            att: tau_coef(0.005, sr),
            rel: tau_coef(0.15, sr),
            lfo_amt: 0.0,
            shape: 0,
            sync: true,
            hz: 1.0,
            quarters: 1.0,
            stereo: 0.0,
            mix: 1.0,
            env: 0.0,
            phase: 0.0,
            countdown: 0,
            turns: 0,
            svf: [Svf::default(); 2],
        }
    }
}

impl Device for AutoFilter {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.kind = (v.round().max(0.0) as u8).min(3),
            1 => self.cutoff = v,
            2 => self.res = v,
            3 => self.env_amt = v,
            4 => self.att = tau_coef(v / 1000.0, self.sr),
            5 => self.rel = tau_coef(v / 1000.0, self.sr),
            6 => self.lfo_amt = v,
            7 => self.shape = (v.round().max(0.0) as u8).min(5),
            8 => self.sync = v >= 0.5,
            9 => self.hz = v,
            10 => self.quarters = RATE_QUARTERS[(v.round().max(0.0) as usize).min(RATE_QUARTERS.len() - 1)],
            11 => self.stereo = v as f64 / 360.0,
            12 => self.mix = v,
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], ctx: &ProcessCtx) {
        // Quarter notes per sample, and the LFO's cycles per sample.
        let qps = ctx.bpm as f64 / 60.0 / self.sr as f64;
        let cps = if self.sync { qps / self.quarters } else { self.hz as f64 / self.sr as f64 };
        let locked = self.sync && ctx.playing;
        for (j, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            // The envelope follows the louder channel.
            let a = l.abs().max(r.abs());
            let k = if a > self.env { self.att } else { self.rel };
            self.env = a + (self.env - a) * k;
            // Position of the LFO in cycles: from the song when locked to it.
            // Locked, it is rounded to a billionth of a cycle: the song position reaches a
            // run with its own rounding, and at a cycle start (where Random, the saws and the
            // square jump) two roundings of the same position must not land on either side.
            let pos = if locked {
                ((ctx.ppq + j as f64 * qps) / self.quarters * 1e9).round() / 1e9
            } else {
                self.turns as f64 + self.phase
            };
            // Every SUB samples, counted across calls so the result does not depend on how
            // the audio is cut into blocks.
            if self.countdown == 0 {
                self.countdown = SUB;
                self.cutoff_cur *= (self.cutoff / self.cutoff_cur).powf(0.25);
                for c in 0..2 {
                    let p = pos + if c == 1 { self.stereo } else { 0.0 };
                    let v = if self.shape == 5 { random(p.floor() as i64, c) } else { lfo(self.shape, p.rem_euclid(1.0)) };
                    let oct = self.env_amt * ENV_OCTAVES * self.env.min(1.0) + self.lfo_amt * LFO_OCTAVES * v;
                    let f = (self.cutoff_cur * oct.exp2()).clamp(20.0, self.sr * 0.45);
                    self.svf[c].set(f, self.res, self.sr);
                }
            }
            self.countdown -= 1;
            for (x, svf) in [l, r].into_iter().zip(self.svf.iter_mut()) {
                let dry = *x;
                let o = svf.tick(dry);
                let wet = match self.kind {
                    0 => o.low,
                    1 => o.band,
                    2 => o.high,
                    _ => o.low + o.high,
                };
                *x = dry + (wet - dry) * self.mix;
            }
            if locked {
                // Carry on from where the song is, should the transport stop.
                self.turns = pos.floor() as i64;
                self.phase = pos - pos.floor();
            } else {
                self.phase += cps;
                if self.phase >= 1.0 {
                    let w = self.phase.floor();
                    self.turns = self.turns.wrapping_add(w as i64);
                    self.phase -= w;
                }
            }
        }
    }
}
