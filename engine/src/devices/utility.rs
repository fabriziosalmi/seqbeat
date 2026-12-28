//! Utility: gain, balance, stereo width, phase invert per channel, mute and Bass Mono
//! (no side signal below a frequency). With every control at its default the output is
//! the input, bit for bit.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Lr4, db_to_lin};

static OFF_ON: [&std::ffi::CStr; 2] = [c"Off", c"On"];

pub static PARAMS: [ParamInfo; 8] = [
    ParamInfo::new(c"Gain", c"Level", -36.0, 36.0, 0.0, Unit::Db),
    ParamInfo::new(c"Mute", c"Level", 0.0, 1.0, 0.0, Unit::Choice).choices(&OFF_ON),
    ParamInfo::new(c"Balance", c"Stereo", -1.0, 1.0, 0.0, Unit::Percent),
    ParamInfo::new(c"Width", c"Stereo", 0.0, 4.0, 1.0, Unit::Percent),
    ParamInfo::new(c"Invert L", c"Phase", 0.0, 1.0, 0.0, Unit::Choice).choices(&OFF_ON),
    ParamInfo::new(c"Invert R", c"Phase", 0.0, 1.0, 0.0, Unit::Choice).choices(&OFF_ON),
    ParamInfo::new(c"Bass Mono", c"Bass", 0.0, 1.0, 0.0, Unit::Choice).choices(&OFF_ON),
    ParamInfo::new(c"Bass Freq", c"Bass", 50.0, 500.0, 120.0, Unit::Hz).log(),
];

/// Bass Mono: the side signal through a Linkwitz-Riley high-pass, the mid signal through
/// the matching all-pass (its low-pass plus its high-pass), so both keep the same phase.
#[derive(Clone, Copy, Default)]
struct BassMono {
    mid_lp: Lr4,
    mid_hp: Lr4,
    side_hp: Lr4,
}

/// Gain changes glide over this many samples, so they do not click.
const RAMP: f32 = 256.0;

/// A linear glide that lands exactly on its target.
#[derive(Clone, Copy)]
struct Glide {
    cur: f32,
    target: f32,
    step: f32,
}

impl Glide {
    fn new(v: f32) -> Self {
        Glide { cur: v, target: v, step: 0.0 }
    }

    fn set(&mut self, v: f32) {
        self.target = v;
        self.step = (v - self.cur) / RAMP;
    }

    #[inline]
    fn tick(&mut self) -> f32 {
        if self.cur != self.target {
            let next = self.cur + self.step;
            self.cur = if (self.step > 0.0 && next >= self.target) || (self.step < 0.0 && next <= self.target) || self.step == 0.0 {
                self.target
            } else {
                next
            };
        }
        self.cur
    }
}

pub struct Utility {
    gain: f32,
    mute: bool,
    balance: f32,
    inv: [bool; 2],
    /// Gain of each channel, with balance, mute and phase in it.
    ch: [Glide; 2],
    width: Glide,
    sr: f32,
    bass_mono: bool,
    bass_f: f32,
    bass: BassMono,
}

impl Utility {
    pub fn new(sr: f32) -> Self {
        let mut u = Utility {
            gain: 1.0,
            mute: false,
            balance: 0.0,
            inv: [false; 2],
            ch: [Glide::new(1.0); 2],
            width: Glide::new(1.0),
            sr,
            bass_mono: false,
            bass_f: 120.0,
            bass: BassMono::default(),
        };
        u.set_bass();
        u
    }

    fn set_bass(&mut self) {
        let (f, sr) = (self.bass_f, self.sr);
        self.bass.mid_lp.set(false, f, sr);
        self.bass.mid_hp.set(true, f, sr);
        self.bass.side_hp.set(true, f, sr);
    }

    fn update(&mut self) {
        let g = if self.mute { 0.0 } else { self.gain };
        let bal = [(1.0 - self.balance).min(1.0), (1.0 + self.balance).min(1.0)];
        for i in 0..2 {
            let sign = if self.inv[i] { -1.0 } else { 1.0 };
            self.ch[i].set(g * bal[i] * sign);
        }
    }
}

impl Device for Utility {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.gain = db_to_lin(v),
            1 => self.mute = v >= 0.5,
            2 => self.balance = v,
            3 => {
                self.width.set(v);
                return;
            }
            4 => self.inv[0] = v >= 0.5,
            5 => self.inv[1] = v >= 0.5,
            6 => {
                // Switched on, the filters start from rest.
                if (v >= 0.5) && !self.bass_mono {
                    self.bass = BassMono::default();
                    self.set_bass();
                }
                self.bass_mono = v >= 0.5;
                return;
            }
            7 => {
                self.bass_f = v;
                self.set_bass();
                return;
            }
            _ => return,
        }
        self.update();
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let w = self.width.tick();
            let (mut a, mut b) = (*l, *r);
            if w != 1.0 {
                let m = 0.5 * (a + b);
                let s = 0.5 * (a - b) * w;
                a = m + s;
                b = m - s;
            }
            if self.bass_mono {
                let (m, s) = (0.5 * (a + b), 0.5 * (a - b));
                let bm = &mut self.bass;
                let m = bm.mid_lp.tick(m) + bm.mid_hp.tick(m);
                let s = bm.side_hp.tick(s);
                a = m + s;
                b = m - s;
            }
            *l = a * self.ch[0].tick();
            *r = b * self.ch[1].tick();
        }
    }
}
