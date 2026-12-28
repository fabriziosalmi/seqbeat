//! Crusher: bit depth reduction and sample-and-hold downsampling.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};

pub static PARAMS: [ParamInfo; 3] = [
    ParamInfo::new(c"Bits", c"Crush", 1.0, 16.0, 8.0, Unit::Bits),
    ParamInfo::new(c"Downsample", c"Crush", 1.0, 32.0, 4.0, Unit::Factor),
    ParamInfo::new(c"Mix", c"Output", 0.0, 1.0, 1.0, Unit::Percent),
];

pub struct Crusher {
    step: f32,
    factor: u32,
    mix: f32,
    count: u32,
    held: [f32; 2],
}

impl Crusher {
    pub fn new(_sr: f32) -> Self {
        Crusher { step: 2.0 / 256.0, factor: 4, mix: 1.0, count: 0, held: [0.0; 2] }
    }
}

impl Device for Crusher {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.step = 2.0 / 2f32.powf(v.round()),
            1 => self.factor = v.round().max(1.0) as u32,
            2 => self.mix = v,
            _ => {}
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.count == 0 {
                self.held[0] = (*l / self.step).round() * self.step;
                self.held[1] = (*r / self.step).round() * self.step;
            }
            self.count += 1;
            if self.count >= self.factor {
                self.count = 0;
            }
            *l += (self.held[0] - *l) * self.mix;
            *r += (self.held[1] - *r) * self.mix;
        }
    }
}
