//! Delay: tempo-synced stereo or ping-pong delay with a damped feedback path.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{OnePole, Smooth, tau_coef};

pub static PARAMS: [ParamInfo; 5] = [
    ParamInfo::new(c"Time", c"Delay", 1.0, 16.0, 3.0, Unit::Steps),
    ParamInfo::new(c"Feedback", c"Delay", 0.0, 0.95, 0.45, Unit::Percent),
    ParamInfo::new(c"Mode", c"Delay", 0.0, 1.0, 1.0, Unit::Choice).choices(&[c"Stereo", c"Ping-Pong"]),
    ParamInfo::new(c"Tone", c"Output", 500.0, 20_000.0, 5000.0, Unit::Hz).log(),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 0.3, Unit::Percent),
];

/// Longest delay: 16 steps at 60 BPM is 4 s.
const MAX_SECONDS: f32 = 4.5;
/// Smoothing time constant for feedback and mix (5 ms).
const PARAM_TAU_S: f32 = 0.005;
/// Smoothing time constant for delay-time glide (~40 ms, sample-rate independent).
const GLIDE_TAU_S: f32 = 0.04;

pub struct Delay {
    sr: f32,
    steps: f32,
    feedback: Smooth,
    ping_pong: bool,
    mix: Smooth,
    primed: bool,
    buf: [Vec<f32>; 2],
    w: usize,
    /// Delay in samples, glides towards the tempo-synced target.
    d: f32,
    glide_k: f32,
    tone: [OnePole; 2],
}

impl Delay {
    pub fn new(sr: f32) -> Self {
        let n = (sr * MAX_SECONDS) as usize + 4;
        Delay {
            sr,
            steps: 3.0,
            feedback: Smooth::new(0.45, PARAM_TAU_S, sr),
            ping_pong: true,
            mix: Smooth::new(0.3, PARAM_TAU_S, sr),
            primed: false,
            buf: [vec![0.0; n], vec![0.0; n]],
            w: 0,
            d: 0.0,
            glide_k: tau_coef(GLIDE_TAU_S, sr),
            tone: [OnePole::default(); 2],
        }
    }

    #[inline]
    fn read(buf: &[f32], w: usize, d: f32) -> f32 {
        let n = buf.len();
        let pos = w as f32 + n as f32 - d;
        let i = pos as usize;
        let t = pos - i as f32;
        // 4-point cubic Hermite interpolation to preserve highs during fractional delay / glide.
        let xm1 = buf[(i + n - 1) % n];
        let x0 = buf[i % n];
        let x1 = buf[(i + 1) % n];
        let x2 = buf[(i + 2) % n];
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * t + c2) * t + c1) * t + x0
    }
}

impl Device for Delay {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.steps = v.round(),
            1 => self.feedback.target = v,
            2 => self.ping_pong = v >= 0.5,
            3 => {
                for t in &mut self.tone {
                    t.set(v, self.sr);
                }
            }
            4 => self.mix.target = v,
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], ctx: &ProcessCtx) {
        if !self.primed {
            self.feedback.snap();
            self.mix.snap();
            self.primed = true;
        }
        let n = self.buf[0].len();
        let target = (self.steps * 60.0 / (ctx.bpm * 4.0) * self.sr).clamp(2.0, (n - 3) as f32);
        if self.d == 0.0 {
            self.d = target;
        }
        let [bl, br] = &mut self.buf;
        let [tl, tr] = &mut self.tone;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.d = target + (self.d - target) * self.glide_k;
            let fb = self.feedback.tick();
            let mix = self.mix.tick();
            let dl = tl.tick(Self::read(bl, self.w, self.d));
            let dr = tr.tick(Self::read(br, self.w, self.d));
            let (wl, wr) = if self.ping_pong {
                ((*l + *r) * 0.5 + dr * fb, dl * fb)
            } else {
                (*l + dl * fb, *r + dr * fb)
            };
            bl[self.w] = wl;
            br[self.w] = wr;
            self.w = (self.w + 1) % n;
            *l += (dl - *l) * mix;
            *r += (dr - *r) * mix;
        }
    }
}
