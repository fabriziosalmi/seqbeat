//! Reverb: Schroeder/Moorer network (8 damped combs, 4 allpasses per side, the
//! public-domain Freeverb topology) with predelay and stereo width.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::Smooth;

pub static PARAMS: [ParamInfo; 5] = [
    ParamInfo::new(c"Size", c"Room", 0.0, 1.0, 0.65, Unit::Percent),
    ParamInfo::new(c"Damping", c"Room", 0.0, 1.0, 0.45, Unit::Percent),
    ParamInfo::new(c"Width", c"Room", 0.0, 1.0, 1.0, Unit::Percent),
    ParamInfo::new(c"Predelay", c"Output", 0.0, 200.0, 15.0, Unit::Ms),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 0.25, Unit::Percent),
];

const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const SPREAD: usize = 23;
const INPUT_GAIN: f32 = 0.015;
const WET_SCALE: f32 = 3.0;

struct Comb {
    buf: Vec<f32>,
    i: usize,
    store: f32,
}

impl Comb {
    #[inline]
    fn tick(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.i];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.i] = x + self.store * feedback;
        self.i += 1;
        if self.i == self.buf.len() {
            self.i = 0;
        }
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    i: usize,
}

impl Allpass {
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let b = self.buf[self.i];
        self.buf[self.i] = x + b * 0.5;
        self.i += 1;
        if self.i == self.buf.len() {
            self.i = 0;
        }
        b - x
    }
}

struct Side {
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
}

impl Side {
    fn new(sr: f32, spread: usize) -> Self {
        let scale = sr / 44_100.0;
        let len = |n: usize| (((n + spread) as f32 * scale) as usize).max(1);
        Side {
            combs: COMBS.iter().map(|&n| Comb { buf: vec![0.0; len(n)], i: 0, store: 0.0 }).collect(),
            allpasses: ALLPASSES.iter().map(|&n| Allpass { buf: vec![0.0; len(n)], i: 0 }).collect(),
        }
    }

    #[inline]
    fn tick(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let mut acc = 0.0;
        for c in &mut self.combs {
            acc += c.tick(x, feedback, damp);
        }
        for a in &mut self.allpasses {
            acc = a.tick(acc);
        }
        acc
    }
}

/// Smoothing time constant for feedback, damping, width and mix (5 ms).
const PARAM_TAU_S: f32 = 0.005;

pub struct Reverb {
    sr: f32,
    feedback: Smooth,
    damp: Smooth,
    width: Smooth,
    mix: Smooth,
    primed: bool,
    pre: Vec<f32>,
    pre_w: usize,
    pre_d: usize,
    sides: [Side; 2],
}

impl Reverb {
    pub fn new(sr: f32) -> Self {
        Reverb {
            sr,
            feedback: Smooth::new(0.7 + 0.65 * 0.28, PARAM_TAU_S, sr),
            damp: Smooth::new(0.45 * 0.4, PARAM_TAU_S, sr),
            width: Smooth::new(1.0, PARAM_TAU_S, sr),
            mix: Smooth::new(0.25, PARAM_TAU_S, sr),
            primed: false,
            pre: vec![0.0; (sr * 0.21) as usize + 1],
            pre_w: 0,
            pre_d: ((15.0 / 1000.0 * sr) as usize).min((sr * 0.21) as usize),
            sides: [Side::new(sr, 0), Side::new(sr, SPREAD)],
        }
    }
}

impl Device for Reverb {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.feedback.target = 0.7 + v * 0.28,
            1 => self.damp.target = v * 0.4,
            2 => self.width.target = v,
            3 => self.pre_d = ((v / 1000.0 * self.sr) as usize).min(self.pre.len() - 1),
            4 => self.mix.target = v,
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        if !self.primed {
            self.feedback.snap();
            self.damp.snap();
            self.width.snap();
            self.mix.snap();
            self.primed = true;
        }
        let n = self.pre.len();
        let [sl, sr] = &mut self.sides;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let feedback = self.feedback.tick();
            let damp = self.damp.tick();
            let width = self.width.tick();
            let mix = self.mix.tick();
            let wet = mix * WET_SCALE;
            let wet1 = wet * (width * 0.5 + 0.5);
            let wet2 = wet * ((1.0 - width) * 0.5);
            let dry = 1.0 - mix;
            self.pre[self.pre_w] = (*l + *r) * INPUT_GAIN;
            let x = self.pre[(self.pre_w + n - self.pre_d) % n];
            self.pre_w = (self.pre_w + 1) % n;
            let ol = sl.tick(x, feedback, damp);
            let or = sr.tick(x, feedback, damp);
            let (dl, dr) = (*l, *r);
            *l = ol * wet1 + or * wet2 + dl * dry;
            *r = or * wet1 + ol * wet2 + dr * dry;
        }
    }
}
