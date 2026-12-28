//! Saturator: a choice of waveshaping curves, run at 4x so the harmonics they make do not
//! fold back, with dry/wet mix.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Os4, db_to_lin, oversampled};

pub static CURVES: [&std::ffi::CStr; 6] =
    [c"Analog Clip", c"Soft Sine", c"Medium Curve", c"Hard Curve", c"Sine Fold", c"Digital Clip"];

pub static PARAMS: [ParamInfo; 4] = [
    ParamInfo::new(c"Drive", c"Shape", -12.0, 36.0, 6.0, Unit::Db),
    ParamInfo::new(c"Curve", c"Shape", 0.0, 5.0, 0.0, Unit::Choice).choices(&CURVES),
    ParamInfo::new(c"Output", c"Output", -36.0, 6.0, 0.0, Unit::Db),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 1.0, Unit::Percent),
];

/// The curve `kind` (an index into [`CURVES`]) at `x`. All of them are odd, so they add
/// no DC, and pass small signals at unit gain.
#[inline]
pub fn shape(kind: u8, x: f32) -> f32 {
    use std::f32::consts::FRAC_PI_2;
    match kind {
        0 => x.tanh(),
        1 => x.clamp(-FRAC_PI_2, FRAC_PI_2).sin(),
        2 => x / (1.0 + x.abs()),
        3 => {
            // A cubic with a hard knee at 1: 1.5 (x - x^3 / 3), then flat.
            let c = x.clamp(-1.0, 1.0);
            1.5 * (c - c * c * c / 3.0)
        }
        4 => x.sin(),
        _ => x.clamp(-1.0, 1.0),
    }
}

pub struct Saturator {
    drive: f32,
    curve: u8,
    out: f32,
    mix: f32,
    os: [Os4; 2],
}

impl Default for Saturator {
    fn default() -> Self {
        Self::new()
    }
}

impl Saturator {
    pub fn new() -> Self {
        Saturator { drive: 1.0, curve: 0, out: 1.0, mix: 1.0, os: [Os4::default(); 2] }
    }
}

impl Device for Saturator {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.drive = db_to_lin(v),
            1 => self.curve = (v.round().max(0.0) as u8).min(5),
            2 => self.out = db_to_lin(v),
            3 => self.mix = v,
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        let (drive, curve, mix, out) = (self.drive, self.curve, self.mix, self.out);
        // Dry and wet are mixed at 4x, so both go through the same filters and line up.
        oversampled(&mut self.os, left, right, |_, x| (x + (shape(curve, x * drive) - x) * mix) * out);
    }
}
