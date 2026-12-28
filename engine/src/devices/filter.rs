//! Filter: resonant state variable filter with low, band and high pass modes.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Svf, db_to_lin};

pub static PARAMS: [ParamInfo; 4] = [
    ParamInfo::new(c"Mode", c"Filter", 0.0, 2.0, 0.0, Unit::Choice).choices(&[c"Low Pass", c"Band Pass", c"High Pass"]),
    ParamInfo::new(c"Cutoff", c"Filter", 20.0, 20_000.0, 1200.0, Unit::Hz).log(),
    ParamInfo::new(c"Resonance", c"Filter", 0.0, 1.0, 0.25, Unit::Percent),
    ParamInfo::new(c"Drive", c"Filter", 0.0, 24.0, 0.0, Unit::Db),
];

/// The cutoff glides towards its target every SUB samples, so sweeps do not zipper.
const SUB: usize = 16;

pub struct Filter {
    sr: f32,
    mode: u8,
    cutoff: f32,
    cutoff_cur: f32,
    res: f32,
    drive: f32,
    svf: [Svf; 2],
}

impl Filter {
    pub fn new(sr: f32) -> Self {
        Filter { sr, mode: 0, cutoff: 1200.0, cutoff_cur: 1200.0, res: 0.25, drive: 1.0, svf: [Svf::default(); 2] }
    }
}

impl Device for Filter {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.mode = v.round() as u8,
            1 => self.cutoff = v,
            2 => self.res = v,
            3 => self.drive = db_to_lin(v),
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        let n = left.len();
        let mut i = 0;
        while i < n {
            let end = (i + SUB).min(n);
            // Glide in the log domain: about 5 ms to settle at 48 kHz.
            self.cutoff_cur *= (self.cutoff / self.cutoff_cur).powf(0.25);
            for s in &mut self.svf {
                s.set(self.cutoff_cur, self.res, self.sr);
            }
            for (buf, svf) in [&mut left[i..end], &mut right[i..end]].into_iter().zip(self.svf.iter_mut()) {
                for x in buf.iter_mut() {
                    let input = if self.drive > 1.0 { (*x * self.drive).tanh() } else { *x };
                    let o = svf.tick(input);
                    *x = match self.mode {
                        0 => o.low,
                        1 => o.band,
                        _ => o.high,
                    };
                }
            }
            i = end;
        }
    }
}
