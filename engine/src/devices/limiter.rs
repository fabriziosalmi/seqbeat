//! Limiter: the master's lookahead limiter as an effect on any track, return or the
//! master's chain (see [`crate::limiter`]). It keeps every output sample (or, in True Peak
//! mode, every peak between samples) at or below the ceiling without bending the
//! waveform, and outputs its audio late by its lookahead (plus 33 samples in True Peak
//! mode), which it reports, so delay compensation keeps the other tracks with it.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::limiter::{LOOKAHEAD_MS, MasterLimiter};

static LOOKAHEADS: [&std::ffi::CStr; 3] = [c"1.5 ms", c"3 ms", c"6 ms"];
static MODES: [&std::ffi::CStr; 2] = [c"Sample", c"True Peak"];

pub static PARAMS: [ParamInfo; 5] = [
    ParamInfo::new(c"Gain", c"Limiter", -24.0, 24.0, 0.0, Unit::Db),
    ParamInfo::new(c"Ceiling", c"Limiter", -24.0, 0.0, -0.3, Unit::Db),
    ParamInfo::new(c"Release", c"Limiter", 1.0, 1000.0, 100.0, Unit::Ms).log(),
    ParamInfo::new(c"Lookahead", c"Limiter", 0.0, 2.0, 1.0, Unit::Choice).choices(&LOOKAHEADS),
    ParamInfo::new(c"Mode", c"Limiter", 0.0, 1.0, 1.0, Unit::Choice).choices(&MODES),
];

pub struct Limiter {
    lim: MasterLimiter,
    look: usize,
}

impl Limiter {
    pub fn new(sr: f32) -> Self {
        let mut lim = MasterLimiter::new(sr);
        lim.set_ceiling(-0.3);
        lim.set_release(100.0);
        lim.set_lookahead(LOOKAHEAD_MS[1]);
        lim.set_true_peak(true);
        Limiter { lim, look: 1 }
    }

    /// Samples the last-resort instant cut acted on (should stay 0).
    pub fn safety(&self) -> u64 {
        self.lim.safety
    }
}

impl Device for Limiter {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.lim.set_gain(v),
            1 => self.lim.set_ceiling(v),
            2 => self.lim.set_release(v),
            // A new lookahead or mode starts the limiter over: only when it changes.
            3 => {
                let i = (v.round() as usize).min(LOOKAHEAD_MS.len() - 1);
                if i != self.look {
                    self.look = i;
                    self.lim.set_lookahead(LOOKAHEAD_MS[i]);
                }
            }
            4 => self.lim.set_true_peak(v >= 0.5),
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (a, b, _) = self.lim.tick(*l, *r);
            *l = a;
            *r = b;
        }
    }

    fn latency(&self) -> u32 {
        self.lim.latency_frames() as u32
    }
}
