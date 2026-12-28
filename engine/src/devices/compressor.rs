//! Compressor: stereo-linked peak compressor with makeup gain and parallel mix.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Smooth, db_to_lin, lin_to_db, tau_coef};

pub static PARAMS: [ParamInfo; 6] = [
    ParamInfo::new(c"Threshold", c"Detector", -60.0, 0.0, -18.0, Unit::Db),
    ParamInfo::new(c"Ratio", c"Detector", 1.0, 20.0, 4.0, Unit::Ratio).log(),
    ParamInfo::new(c"Attack", c"Timing", 0.1, 100.0, 5.0, Unit::Ms).log(),
    ParamInfo::new(c"Release", c"Timing", 10.0, 1000.0, 120.0, Unit::Ms).log(),
    ParamInfo::new(c"Makeup", c"Output", -24.0, 24.0, 3.0, Unit::Db),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 1.0, Unit::Percent),
];

/// Smoothing time constant for makeup and mix (5 ms).
const PARAM_TAU_S: f32 = 0.005;

pub struct Compressor {
    sr: f32,
    threshold: f32,
    slope: f32,
    att: f32,
    rel: f32,
    makeup: Smooth,
    mix: Smooth,
    primed: bool,
    /// Current gain reduction in dB (positive).
    gr: f32,
}

impl Compressor {
    pub fn new(sr: f32) -> Self {
        Compressor {
            sr,
            threshold: -18.0,
            slope: 1.0 - 1.0 / 4.0,
            att: tau_coef(0.005, sr),
            rel: tau_coef(0.120, sr),
            makeup: Smooth::new(3.0, PARAM_TAU_S, sr),
            mix: Smooth::new(1.0, PARAM_TAU_S, sr),
            primed: false,
            gr: 0.0,
        }
    }
}

impl Device for Compressor {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.threshold = v,
            1 => self.slope = 1.0 - 1.0 / v.max(1.0),
            2 => self.att = tau_coef(v / 1000.0, self.sr),
            3 => self.rel = tau_coef(v / 1000.0, self.sr),
            4 => self.makeup.target = v,
            5 => self.mix.target = v,
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        if !self.primed {
            self.makeup.snap();
            self.mix.snap();
            self.primed = true;
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let peak = l.abs().max(r.abs());
            let over = lin_to_db(peak) - self.threshold;
            let target = if over > 0.0 { over * self.slope } else { 0.0 };
            let k = if target > self.gr { self.att } else { self.rel };
            self.gr = target + (self.gr - target) * k;
            let makeup = self.makeup.tick();
            let mix = self.mix.tick();
            let g = db_to_lin(makeup - self.gr);
            let wet_mix = mix * g + (1.0 - mix);
            *l *= wet_mix;
            *r *= wet_mix;
        }
    }
}
