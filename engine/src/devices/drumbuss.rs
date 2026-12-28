//! Drum Buss: a drum group processor. In order: trim, an optional fixed compressor, soft
//! drive, crunch (distortion of the band above 1 kHz), damping (a low-pass), a transient
//! shaper and boom (a resonant low band that rings after each hit), then dry/wet and
//! output. Everything runs at 4x, dry and wet mixed there, so they line up.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Os4, Svf, db_to_lin, lin_to_db, tau_coef};

static OFF_ON: [&std::ffi::CStr; 2] = [c"Off", c"On"];

pub static PARAMS: [ParamInfo; 11] = [
    ParamInfo::new(c"Trim", c"Input", -24.0, 0.0, 0.0, Unit::Db),
    ParamInfo::new(c"Comp", c"Input", 0.0, 1.0, 0.0, Unit::Choice).choices(&OFF_ON),
    ParamInfo::new(c"Drive", c"Color", 0.0, 1.0, 0.2, Unit::Percent),
    ParamInfo::new(c"Crunch", c"Color", 0.0, 1.0, 0.0, Unit::Percent),
    ParamInfo::new(c"Damp", c"Color", 500.0, 20_000.0, 20_000.0, Unit::Hz).log(),
    ParamInfo::new(c"Transients", c"Color", -1.0, 1.0, 0.0, Unit::Percent),
    ParamInfo::new(c"Boom", c"Boom", 0.0, 1.0, 0.0, Unit::Percent),
    ParamInfo::new(c"Freq", c"Boom", 30.0, 90.0, 60.0, Unit::Hz).log(),
    ParamInfo::new(c"Decay", c"Boom", 0.0, 1.0, 0.5, Unit::Percent),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 1.0, Unit::Percent),
    ParamInfo::new(c"Output", c"Output", -24.0, 12.0, 0.0, Unit::Db),
];

/// The fixed compressor: threshold, ratio, attack, release, makeup.
const COMP: (f32, f32, f32, f32, f32) = (-20.0, 4.0, 0.002, 0.040, 4.0);
/// Drive at 100%, in dB of gain into the soft clip.
const DRIVE_DB: f32 = 24.0;
/// Where crunch starts.
const CRUNCH_HZ: f32 = 1000.0;

#[derive(Clone, Copy, Default)]
struct Chan {
    crunch: Svf,
    damp: Svf,
    boom: Svf,
    fast: f32,
    slow: f32,
}

pub struct DrumBuss {
    /// 4x the engine rate: every filter and envelope here runs at it.
    sr4: f32,
    trim: f32,
    comp: bool,
    drive: f32,
    crunch: f32,
    damp: f32,
    transients: f32,
    boom: f32,
    boom_freq: f32,
    boom_res: f32,
    mix: f32,
    out: f32,
    gr: f32,
    comp_att: f32,
    comp_rel: f32,
    fast_att: f32,
    fast_rel: f32,
    slow_att: f32,
    slow_rel: f32,
    ch: [Chan; 2],
    os: [Os4; 2],
}

impl DrumBuss {
    pub fn new(sr: f32) -> Self {
        let sr4 = sr * 4.0;
        let mut d = DrumBuss {
            sr4,
            trim: 1.0,
            comp: false,
            drive: 0.2,
            crunch: 0.0,
            damp: 20_000.0,
            transients: 0.0,
            boom: 0.0,
            boom_freq: 60.0,
            boom_res: 0.5,
            mix: 1.0,
            out: 1.0,
            gr: 0.0,
            comp_att: tau_coef(COMP.2, sr4),
            comp_rel: tau_coef(COMP.3, sr4),
            fast_att: tau_coef(0.0005, sr4),
            fast_rel: tau_coef(0.020, sr4),
            slow_att: tau_coef(0.015, sr4),
            slow_rel: tau_coef(0.120, sr4),
            ch: [Chan::default(); 2],
            os: [Os4::default(); 2],
        };
        d.filters();
        d
    }

    fn filters(&mut self) {
        for c in &mut self.ch {
            c.crunch.set(CRUNCH_HZ, 0.0, self.sr4);
            c.damp.set(self.damp, 0.0, self.sr4);
            c.boom.set(self.boom_freq, self.boom_res, self.sr4);
        }
    }
}

impl Device for DrumBuss {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.trim = db_to_lin(v),
            1 => self.comp = v >= 0.5,
            2 => self.drive = v,
            3 => self.crunch = v,
            4 => self.damp = v,
            5 => self.transients = v,
            6 => self.boom = v,
            7 => self.boom_freq = v,
            // Decay 0..100% sets the boom resonance from Q 1.7 to 25.
            8 => self.boom_res = 0.7 + 0.28 * v,
            9 => self.mix = v,
            10 => self.out = db_to_lin(v),
            _ => {}
        }
        if matches!(index, 4 | 7 | 8) {
            self.filters();
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        let drive = db_to_lin(self.drive * DRIVE_DB);
        let damp_on = self.damp < 19_999.0;
        let mix = self.mix;
        // The compressor is stereo-linked: it follows the louder channel at each 4x sample,
        // so the two channels run side by side.
        let n = left.len();
        for i in 0..n {
            let mut ul = self.os[0].up(left[i]);
            let mut ur = self.os[1].up(right[i]);
            for k in 0..4 {
                let dry = [ul[k], ur[k]];
                let mut x = [dry[0] * self.trim, dry[1] * self.trim];
                if self.comp {
                    let over = lin_to_db(x[0].abs().max(x[1].abs())) - COMP.0;
                    let target = if over > 0.0 { over * (1.0 - 1.0 / COMP.1) } else { 0.0 };
                    let c = if target > self.gr { self.comp_att } else { self.comp_rel };
                    self.gr = target + (self.gr - target) * c;
                    let g = db_to_lin(COMP.4 - self.gr);
                    x[0] *= g;
                    x[1] *= g;
                }
                for (j, c) in self.ch.iter_mut().enumerate() {
                    let mut v = (x[j] * drive).tanh();
                    if self.crunch > 0.0 {
                        let hi = c.crunch.tick(v).high;
                        v += self.crunch * (0.5 * (8.0 * hi).tanh() - 0.5 * hi);
                    }
                    if damp_on {
                        v = c.damp.tick(v).low;
                    }
                    // Transients: the ratio of a fast to a slow envelope, raised to +-2.
                    let a = v.abs();
                    let kf = if a > c.fast { self.fast_att } else { self.fast_rel };
                    c.fast = a + (c.fast - a) * kf;
                    let ks = if a > c.slow { self.slow_att } else { self.slow_rel };
                    c.slow = a + (c.slow - a) * ks;
                    if self.transients != 0.0 && c.slow > 1e-6 {
                        let ratio = (c.fast / c.slow).clamp(0.25, 4.0);
                        v *= ratio.powf(2.0 * self.transients).clamp(0.1, 4.0);
                    }
                    if self.boom > 0.0 {
                        let o = c.boom.tick(v);
                        // Band output at 0 dB peak gain (band times k), doubled at 100%.
                        let k = 2.0 - 1.96 * self.boom_res;
                        v += 2.0 * self.boom * o.band * k;
                    }
                    let y = dry[j] + (v - dry[j]) * mix;
                    if j == 0 { ul[k] = y } else { ur[k] = y }
                }
            }
            left[i] = self.os[0].down(ul) * self.out;
            right[i] = self.os[1].down(ur) * self.out;
        }
    }
}
