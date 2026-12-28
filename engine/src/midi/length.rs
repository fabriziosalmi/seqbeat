//! Note Length: every note lasts a set length, whatever the clip says. The length is
//! counted in ticks, so it follows tempo changes.

use super::{MidiBuf, MidiCtx, MidiFx, Pitches, is_marker, is_off, is_on, note_off};
use crate::device::{MidiEvent, ParamInfo, Unit};

pub static LENGTHS: [&std::ffi::CStr; 9] = [c"1/64", c"1/32", c"1/16", c"1/8", c"1/4", c"1/2", c"1 bar", c"2 bars", c"4 bars"];
/// Ticks of each length (960 per quarter note).
pub const LENGTH_TICKS: [f64; 9] = [60.0, 120.0, 240.0, 480.0, 960.0, 1920.0, 3840.0, 7680.0, 15360.0];

pub static PARAMS: [ParamInfo; 2] = [
    ParamInfo::new(c"Length", c"Length", 0.0, 8.0, 2.0, Unit::Choice).choices(&LENGTHS),
    ParamInfo::new(c"Gate", c"Length", 0.1, 2.0, 1.0, Unit::Percent),
];

pub struct NoteLength {
    ticks: f64,
    gate: f64,
    sounding: Pitches,
    /// Ticks from the start of the current run to each sounding note's end.
    due: [f64; 128],
}

impl Default for NoteLength {
    fn default() -> Self {
        Self::new()
    }
}

impl NoteLength {
    pub fn new() -> Self {
        NoteLength { ticks: LENGTH_TICKS[2], gate: 1.0, sounding: Pitches::default(), due: [0.0; 128] }
    }

    fn len(&self) -> f64 {
        self.ticks * self.gate
    }
}

impl MidiFx for NoteLength {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.ticks = LENGTH_TICKS[(v.round().max(0.0) as usize).min(LENGTH_TICKS.len() - 1)],
            1 => self.gate = v as f64,
            _ => {}
        }
    }

    fn process(&mut self, input: &[MidiEvent], out: &mut MidiBuf, ctx: &MidiCtx) {
        let ch = ctx.channel;
        let playing = ctx.tps > 0.0;
        for e in input {
            if is_marker(e) {
                for p in 0..128u8 {
                    if self.sounding.has(p) {
                        let at = if playing { ctx.offset(self.due[p as usize]).min(e.offset) } else { e.offset };
                        out.push(note_off(ch, at, p));
                    }
                }
                self.sounding.clear();
                out.push(*e);
            } else if is_on(e) {
                let p = e.d1;
                if self.sounding.has(p) {
                    let at = if playing { ctx.offset(self.due[p as usize]).min(e.offset) } else { e.offset };
                    out.push(note_off(ch, at, p));
                }
                out.push(*e);
                self.sounding.set(p, true);
                self.due[p as usize] = e.offset as f64 * ctx.tps + self.len();
            } else if is_off(e) {
                // The note ends at its set length instead.
            } else {
                out.push(*e);
            }
        }
        if !playing {
            return;
        }
        let span = ctx.frames as f64 * ctx.tps;
        for p in 0..128u8 {
            if !self.sounding.has(p) {
                continue;
            }
            let d = self.due[p as usize];
            if let Some(at) = ctx.within(d) {
                out.push(note_off(ch, at, p));
                self.sounding.set(p, false);
            } else {
                self.due[p as usize] = d - span;
            }
        }
    }

    fn reset(&mut self) {
        self.sounding.clear();
    }
}
