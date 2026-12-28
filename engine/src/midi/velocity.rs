//! Velocity: reshapes note-on velocities with a curve, an output range and random spread.

use super::{MidiBuf, MidiCtx, MidiFx, Pitches, Rng, is_marker, is_off, is_on, note_off};
use crate::device::{MidiEvent, ParamInfo, Unit};

pub static PARAMS: [ParamInfo; 4] = [
    ParamInfo::new(c"Drive", c"Curve", -1.0, 1.0, 0.0, Unit::Percent),
    ParamInfo::new(c"Out Low", c"Range", 1.0, 127.0, 1.0, Unit::Count),
    ParamInfo::new(c"Out High", c"Range", 1.0, 127.0, 127.0, Unit::Count),
    ParamInfo::new(c"Random", c"Range", 0.0, 64.0, 0.0, Unit::Count),
];

pub struct Velocity {
    exp: f32,
    low: f32,
    high: f32,
    random: u32,
    rng: Rng,
    /// Notes this effect sounds, released at the marker like every other effect's.
    sounding: Pitches,
}

impl Default for Velocity {
    fn default() -> Self {
        Self::new()
    }
}

impl Velocity {
    pub fn new() -> Self {
        Velocity { exp: 1.0, low: 1.0, high: 127.0, random: 0, rng: Rng::new(), sounding: Pitches::default() }
    }

    /// Output velocity for input `v` (1..127), without the random spread.
    pub fn shape(&self, v: u8) -> f32 {
        let x = (v.clamp(1, 127) as f32 - 1.0) / 126.0;
        self.low + (self.high - self.low) * x.powf(self.exp)
    }
}

impl MidiFx for Velocity {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            // Drive +100 % bends the curve up (x^0.25), -100 % down (x^4).
            0 => self.exp = 4f32.powf(-v),
            1 => self.low = v.round(),
            2 => self.high = v.round(),
            3 => self.random = v.round().max(0.0) as u32,
            _ => {}
        }
    }

    fn process(&mut self, input: &[MidiEvent], out: &mut MidiBuf, ctx: &MidiCtx) {
        for e in input {
            if is_on(e) {
                self.sounding.set(e.d1, true);
                let mut v = self.shape(e.d2);
                if self.random > 0 {
                    v += self.rng.below(2 * self.random + 1) as f32 - self.random as f32;
                }
                out.push(MidiEvent { d2: v.round().clamp(1.0, 127.0) as u8, ..*e });
            } else if is_marker(e) {
                for p in 0..128u8 {
                    if self.sounding.has(p) {
                        out.push(note_off(ctx.channel, e.offset, p));
                    }
                }
                self.sounding.clear();
                self.rng = Rng::new();
                out.push(*e);
            } else {
                if is_off(e) {
                    self.sounding.set(e.d1, false);
                }
                out.push(*e);
            }
        }
    }

    fn reset(&mut self) {
        self.sounding.clear();
        self.rng = Rng::new();
    }
}
