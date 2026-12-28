//! Scale: moves each note to the nearest note of a scale; halfway between two, down.

use super::{Fan, MidiBuf, MidiCtx, MidiFx, is_marker, is_off, is_on};
use crate::device::{MidiEvent, ParamInfo, Unit};

pub static ROOTS: [&std::ffi::CStr; 12] = [c"C", c"C#", c"D", c"D#", c"E", c"F", c"F#", c"G", c"G#", c"A", c"A#", c"B"];

pub static SCALES: [&std::ffi::CStr; 9] = [
    c"Major",
    c"Minor",
    c"Dorian",
    c"Phrygian",
    c"Lydian",
    c"Mixolydian",
    c"Harmonic Minor",
    c"Minor Pentatonic",
    c"Major Pentatonic",
];

/// Pitch classes of each scale, as a 12-bit mask from the root.
const MASKS: [u16; 9] = [
    mask(&[0, 2, 4, 5, 7, 9, 11]),
    mask(&[0, 2, 3, 5, 7, 8, 10]),
    mask(&[0, 2, 3, 5, 7, 9, 10]),
    mask(&[0, 1, 3, 5, 7, 8, 10]),
    mask(&[0, 2, 4, 6, 7, 9, 11]),
    mask(&[0, 2, 4, 5, 7, 9, 10]),
    mask(&[0, 2, 3, 5, 7, 8, 11]),
    mask(&[0, 3, 5, 7, 10]),
    mask(&[0, 2, 4, 7, 9]),
];

const fn mask(degrees: &[u8]) -> u16 {
    let mut m = 0u16;
    let mut i = 0;
    while i < degrees.len() {
        m |= 1 << degrees[i];
        i += 1;
    }
    m
}

pub static PARAMS: [ParamInfo; 2] = [
    ParamInfo::new(c"Root", c"Scale", 0.0, 11.0, 0.0, Unit::Choice).choices(&ROOTS),
    ParamInfo::new(c"Scale", c"Scale", 0.0, 8.0, 1.0, Unit::Choice).choices(&SCALES),
];

#[derive(Default)]
pub struct Scale {
    root: u8,
    mask: u16,
    fan: Fan,
}

impl Scale {
    pub fn new() -> Self {
        Scale { root: 0, mask: MASKS[1], fan: Fan::default() }
    }

    /// The scale note for pitch `p`.
    pub fn map(&self, p: u8) -> u8 {
        let in_scale = |q: i32| (0..=127).contains(&q) && self.mask & (1 << (q - self.root as i32).rem_euclid(12)) != 0;
        let p = p as i32;
        // Nearest first; at the same distance the lower note.
        for d in 0..12 {
            if in_scale(p - d) {
                return (p - d) as u8;
            }
            if in_scale(p + d) {
                return (p + d) as u8;
            }
        }
        p as u8
    }
}

impl MidiFx for Scale {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.root = (v.round() as i32).clamp(0, 11) as u8,
            1 => self.mask = MASKS[(v.round() as usize).min(MASKS.len() - 1)],
            _ => {}
        }
    }

    fn process(&mut self, input: &[MidiEvent], out: &mut MidiBuf, ctx: &MidiCtx) {
        for e in input {
            if is_marker(e) {
                self.fan.all_off(ctx.channel, e.offset, out);
                out.push(*e);
            } else if is_on(e) {
                let q = self.map(e.d1);
                self.fan.on(e.d1, &[(q, e.d2)], ctx.channel, e.offset, out);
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
