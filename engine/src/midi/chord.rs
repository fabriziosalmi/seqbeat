//! Chord: adds up to four notes at fixed intervals to each note.

use super::{Fan, MidiBuf, MidiCtx, MidiFx, is_marker, is_off, is_on};
use crate::device::{MidiEvent, ParamInfo, Unit};

pub static PARAMS: [ParamInfo; 5] = [
    ParamInfo::new(c"Shift 1", c"Shifts", -24.0, 24.0, 7.0, Unit::Semitones),
    ParamInfo::new(c"Shift 2", c"Shifts", -24.0, 24.0, 12.0, Unit::Semitones),
    ParamInfo::new(c"Shift 3", c"Shifts", -24.0, 24.0, 0.0, Unit::Semitones),
    ParamInfo::new(c"Shift 4", c"Shifts", -24.0, 24.0, 0.0, Unit::Semitones),
    ParamInfo::new(c"Velocity", c"Output", 0.0, 1.0, 1.0, Unit::Percent),
];

#[derive(Default)]
pub struct Chord {
    /// Semitones; 0 is off.
    shifts: [i8; 4],
    vel: f32,
    fan: Fan,
}

impl Chord {
    pub fn new() -> Self {
        Chord { shifts: [7, 12, 0, 0], vel: 1.0, fan: Fan::default() }
    }
}

impl MidiFx for Chord {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0..=3 => self.shifts[index] = v.round().clamp(-24.0, 24.0) as i8,
            4 => self.vel = v,
            _ => {}
        }
    }

    fn process(&mut self, input: &[MidiEvent], out: &mut MidiBuf, ctx: &MidiCtx) {
        for e in input {
            if is_marker(e) {
                self.fan.all_off(ctx.channel, e.offset, out);
                out.push(*e);
            } else if is_on(e) {
                let mut outs = [(e.d1, e.d2); 5];
                let mut n = 1;
                for &s in &self.shifts {
                    let q = e.d1 as i32 + s as i32;
                    if s != 0 && (0..=127).contains(&q) {
                        let v = (e.d2 as f32 * self.vel).round().clamp(1.0, 127.0) as u8;
                        outs[n] = (q as u8, v);
                        n += 1;
                    }
                }
                self.fan.on(e.d1, &outs[..n], ctx.channel, e.offset, out);
            } else if is_off(e) {
                self.fan.off(e.d1, ctx.channel, e.offset, out);
            } else {
                out.push(*e);
            }
        }
    }

    fn reset(&mut self) {
        self.fan.reset();
    }
}
