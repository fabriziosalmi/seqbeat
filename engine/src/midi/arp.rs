//! Arpeggiator: plays the held notes one at a time on a tempo grid.
//!
//! Steps fall on multiples of the rate in ticks from the start of the song (or of the
//! session clock), so a note that starts on the grid starts the pattern on that same
//! sample. A step plays the next note of the pattern if any note is held; when every
//! note is released the pattern starts again from its first note. Each played note
//! lasts the gate (a share of one step) and keeps the velocity of the note it comes from.

use super::{MidiBuf, MidiCtx, MidiFx, Rng, is_marker, is_off, is_on, note_off, note_on};
use crate::device::{MidiEvent, ParamInfo, Unit};

pub static STYLES: [&std::ffi::CStr; 5] = [c"Up", c"Down", c"Up-Down", c"Random", c"As Played"];
pub static RATES: [&std::ffi::CStr; 6] = [c"1/32", c"1/16T", c"1/16", c"1/8T", c"1/8", c"1/4"];
/// Ticks of each rate (960 per quarter note).
pub const RATE_TICKS: [f64; 6] = [120.0, 160.0, 240.0, 320.0, 480.0, 960.0];

pub static PARAMS: [ParamInfo; 4] = [
    ParamInfo::new(c"Style", c"Pattern", 0.0, 4.0, 0.0, Unit::Choice).choices(&STYLES),
    ParamInfo::new(c"Rate", c"Pattern", 0.0, 5.0, 2.0, Unit::Choice).choices(&RATES),
    ParamInfo::new(c"Octaves", c"Pattern", 1.0, 4.0, 1.0, Unit::Count),
    ParamInfo::new(c"Gate", c"Notes", 0.05, 1.0, 0.5, Unit::Percent),
];

const MAX_HELD: usize = 16;

pub struct Arpeggiator {
    style: u8,
    rate: f64,
    octaves: u32,
    gate: f64,
    /// Held input notes in the order they arrived.
    held: [(u8, u8); MAX_HELD],
    n_held: usize,
    pos: u32,
    /// Tick of the next step; NaN until the first run that plays.
    next_step: f64,
    /// Where the next run should start if the position moves on without a jump.
    expect: f64,
    regrid: bool,
    sounding: Option<u8>,
    off_at: f64,
    rng: Rng,
}

impl Default for Arpeggiator {
    fn default() -> Self {
        Self::new()
    }
}

impl Arpeggiator {
    pub fn new() -> Self {
        Arpeggiator {
            style: 0,
            rate: RATE_TICKS[2],
            octaves: 1,
            gate: 0.5,
            held: [(0, 0); MAX_HELD],
            n_held: 0,
            pos: 0,
            next_step: f64::NAN,
            expect: f64::NAN,
            regrid: false,
            sounding: None,
            off_at: 0.0,
            rng: Rng::new(),
        }
    }

    fn hold(&mut self, p: u8, v: u8) {
        if let Some(h) = self.held[..self.n_held].iter_mut().find(|h| h.0 == p) {
            h.1 = v;
        } else if self.n_held < MAX_HELD {
            self.held[self.n_held] = (p, v);
            self.n_held += 1;
        }
    }

    fn release(&mut self, p: u8) {
        if let Some(i) = self.held[..self.n_held].iter().position(|h| h.0 == p) {
            self.held.copy_within(i + 1..self.n_held, i);
            self.n_held -= 1;
            if self.n_held == 0 {
                self.pos = 0;
            }
        }
    }

    /// The note the step at pattern position `pos` plays.
    fn pick(&mut self) -> (u8, u8) {
        let n_held = self.n_held;
        let mut notes = [(0u8, 0u8); MAX_HELD];
        notes[..n_held].copy_from_slice(&self.held[..n_held]);
        if self.style != 4 {
            notes[..n_held].sort_unstable_by_key(|h| h.0);
        }
        let n = (n_held as u32) * self.octaves;
        let k = match self.style {
            1 => n - 1 - self.pos % n,
            2 if n > 1 => {
                let c = 2 * n - 2;
                let m = self.pos % c;
                if m < n { m } else { c - m }
            }
            3 => self.rng.below(n),
            _ => self.pos % n,
        };
        let (p, v) = notes[(k % n_held as u32) as usize];
        let q = p as u32 + 12 * (k / n_held as u32);
        (if q <= 127 { q as u8 } else { p }, v)
    }

    fn input(&mut self, e: &MidiEvent, out: &mut MidiBuf, ch: u8) {
        if is_marker(e) {
            if let Some(p) = self.sounding.take() {
                out.push(note_off(ch, e.offset, p));
            }
            self.n_held = 0;
            self.pos = 0;
            self.rng = Rng::new();
            out.push(*e);
        } else if is_on(e) {
            self.hold(e.d1, e.d2);
        } else if is_off(e) {
            self.release(e.d1);
        } else {
            out.push(*e);
        }
    }
}

impl MidiFx for Arpeggiator {
    fn set_param(&mut self, index: usize, v: f32) {
        match index {
            0 => self.style = (v.round().max(0.0) as u8).min(4),
            1 => {
                let r = RATE_TICKS[(v.round().max(0.0) as usize).min(RATE_TICKS.len() - 1)];
                if r != self.rate {
                    self.rate = r;
                    self.regrid = true;
                }
            }
            2 => self.octaves = v.round().clamp(1.0, 4.0) as u32,
            3 => self.gate = v as f64,
            _ => {}
        }
    }

    fn process(&mut self, input: &[MidiEvent], out: &mut MidiBuf, ctx: &MidiCtx) {
        let ch = ctx.channel;
        if ctx.tps <= 0.0 {
            for e in input {
                self.input(e, out, ch);
            }
            self.next_step = f64::NAN;
            return;
        }
        let t0 = ctx.tick;
        let jumped = !self.next_step.is_nan() && (t0 - self.expect).abs() > 1e-3;
        if jumped && let Some(p) = self.sounding.take() {
            out.push(note_off(ch, 0, p));
        }
        if self.next_step.is_nan() || jumped || self.regrid {
            self.next_step = (t0 / self.rate - 1e-9).ceil() * self.rate;
            self.regrid = false;
        }
        let mut i = 0;
        loop {
            let off = self.sounding.and_then(|_| ctx.within(self.off_at - t0));
            let step = ctx.within(self.next_step - t0);
            let ev = input.get(i).map(|e| e.offset);
            // On one sample: the gate end, then the input, then the step.
            let first = [off, ev, step].into_iter().enumerate().filter_map(|(k, o)| o.map(|o| (o, k))).min();
            let Some((at, what)) = first else { break };
            match what {
                0 => {
                    if let Some(p) = self.sounding.take() {
                        out.push(note_off(ch, at, p));
                    }
                }
                1 => {
                    self.input(&input[i], out, ch);
                    i += 1;
                }
                _ => {
                    if self.n_held > 0 {
                        if let Some(p) = self.sounding.take() {
                            out.push(note_off(ch, at, p));
                        }
                        let (p, v) = self.pick();
                        out.push(note_on(ch, at, p, v));
                        self.sounding = Some(p);
                        self.off_at = self.next_step + self.gate * self.rate;
                        self.pos = self.pos.wrapping_add(1);
                    }
                    self.next_step += self.rate;
                }
            }
        }
        self.expect = ctx.end_tick();
    }

    fn reset(&mut self) {
        self.n_held = 0;
        self.pos = 0;
        self.sounding = None;
        self.next_step = f64::NAN;
        self.rng = Rng::new();
    }
}
