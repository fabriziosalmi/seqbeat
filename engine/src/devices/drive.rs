//! Drive: tanh saturation with a tone control and dry/wet mix, run at 4x so the
//! harmonics it makes do not fold back.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{OnePole, Os4, db_to_lin, oversampled};

pub static PARAMS: [ParamInfo; 4] = [
    ParamInfo::new(c"Drive", c"Drive", 0.0, 36.0, 9.0, Unit::Db),
    ParamInfo::new(c"Tone", c"Drive", 500.0, 20_000.0, 12_000.0, Unit::Hz).log(),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 1.0, Unit::Percent),
    ParamInfo::new(c"Output", c"Output", -24.0, 6.0, -3.0, Unit::Db),
];

pub struct Drive {
    sr: f32,
    gain: f32,
    mix: f32,
    out: f32,
    tone: [OnePole; 2],
    os: [Os4; 2],
}

impl Drive {
    pub fn new(sr: f32) -> Self {
        Drive { sr, gain: 1.0, mix: 1.0, out: 1.0, tone: [OnePole::default(); 2], os: [Os4::default(); 2] }
    }
}

impl Device for Drive {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.gain = db_to_lin(v),
            1 => {
                for t in &mut self.tone {
                    // The tone filter runs at 4x.
                    t.set(v, self.sr * 4.0);
                }
            }
            2 => self.mix = v,
            3 => self.out = db_to_lin(v),
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        let (gain, mix, out) = (self.gain, self.mix, self.out);
        let tone = &mut self.tone;
        // Dry and wet are mixed at 4x, so both go through the same filters and line up.
        oversampled(&mut self.os, left, right, |ch, x| {
            let wet = tone[ch].tick((x * gain).tanh());
            (x + (wet - x) * mix) * out
        });
    }
}
