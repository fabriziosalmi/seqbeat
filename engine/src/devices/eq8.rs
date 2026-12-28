//! EQ Eight: eight bands, each a filter of one of eight types (low cut at 48 or 12 dB per
//! octave, low shelf, bell, notch, high shelf, high cut at 12 or 48 dB per octave) with its
//! frequency, gain and Q, in series. The bands work on both channels, on one of them, or
//! on the mid or the side signal. Scale multiplies every band's gain; Output follows.
//! A band that is off, or a bell or shelf at 0 dB, is not run, so at its defaults the
//! output is the input, bit for bit.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Biquad, Smooth, db_to_lin};
use std::ffi::CStr;

pub const BANDS: usize = 8;
/// Parameters of one band, from its first: On, Type, Freq, Gain, Q.
pub const PER_BAND: usize = 5;
pub const CHANNEL: usize = BANDS * PER_BAND;
pub const OUTPUT: usize = CHANNEL + 1;
pub const SCALE: usize = CHANNEL + 2;

static OFF_ON: [&CStr; 2] = [c"Off", c"On"];
pub static TYPES: [&CStr; 8] = [c"Low Cut 48", c"Low Cut 12", c"Low Shelf", c"Bell", c"Notch", c"High Shelf", c"High Cut 12", c"High Cut 48"];
pub static CHANNELS: [&CStr; 5] = [c"Stereo", c"Left", c"Right", c"Mid", c"Side"];

pub const LOW_CUT_48: u8 = 0;
pub const LOW_CUT_12: u8 = 1;
pub const LOW_SHELF: u8 = 2;
pub const BELL: u8 = 3;
pub const NOTCH: u8 = 4;
pub const HIGH_SHELF: u8 = 5;
pub const HIGH_CUT_12: u8 = 6;
pub const HIGH_CUT_48: u8 = 7;

macro_rules! band {
    ($g:literal, $on:expr, $ty:expr, $f:expr) => {
        [
            ParamInfo::new(c"On", $g, 0.0, 1.0, $on, Unit::Choice).choices(&OFF_ON),
            ParamInfo::new(c"Type", $g, 0.0, 7.0, $ty as f32, Unit::Choice).choices(&TYPES),
            ParamInfo::new(c"Freq", $g, 10.0, 22_000.0, $f, Unit::Hz).log(),
            ParamInfo::new(c"Gain", $g, -15.0, 15.0, 0.0, Unit::Db),
            ParamInfo::new(c"Q", $g, 0.1, 18.0, std::f32::consts::FRAC_1_SQRT_2, Unit::None).log(),
        ]
    };
}

const fn flatten(b: [[ParamInfo; PER_BAND]; BANDS], tail: [ParamInfo; 3]) -> [ParamInfo; BANDS * PER_BAND + 3] {
    let mut out = [tail[0]; BANDS * PER_BAND + 3];
    let mut i = 0;
    while i < BANDS {
        let mut j = 0;
        while j < PER_BAND {
            out[i * PER_BAND + j] = b[i][j];
            j += 1;
        }
        i += 1;
    }
    out[CHANNEL] = tail[0];
    out[OUTPUT] = tail[1];
    out[SCALE] = tail[2];
    out
}

/// The defaults follow Live's: a low cut and a high cut, off, at the ends; bells between.
pub static PARAMS: [ParamInfo; BANDS * PER_BAND + 3] = flatten(
    [
        band!(c"1", 0.0, LOW_CUT_12, 30.0),
        band!(c"2", 1.0, LOW_SHELF, 100.0),
        band!(c"3", 1.0, BELL, 250.0),
        band!(c"4", 1.0, BELL, 500.0),
        band!(c"5", 1.0, BELL, 1000.0),
        band!(c"6", 1.0, BELL, 2500.0),
        band!(c"7", 1.0, HIGH_SHELF, 6000.0),
        band!(c"8", 0.0, HIGH_CUT_12, 18_000.0),
    ],
    [
        ParamInfo::new(c"Channel", c"Output", 0.0, 4.0, 0.0, Unit::Choice).choices(&CHANNELS),
        ParamInfo::new(c"Output", c"Output", -12.0, 12.0, 0.0, Unit::Db),
        ParamInfo::new(c"Scale", c"Output", -2.0, 2.0, 1.0, Unit::Percent),
    ],
);

/// Butterworth section Qs of an 8th-order filter (48 dB per octave), lowest first.
const Q_BW8: [f32; 4] = [0.509_795_6, 0.601_344_9, 0.899_976_2, 2.562_915_4];

/// One band of one channel: up to four sections.
#[derive(Clone, Copy, Default)]
struct Band {
    s: [Biquad; 4],
    n: usize,
}

impl Band {
    #[inline]
    fn tick(&mut self, mut x: f32) -> f32 {
        for b in &mut self.s[..self.n] {
            x = b.tick(x);
        }
        x
    }
}

/// Smoothing time constant for output gain (5 ms).
const OUT_TAU_S: f32 = 0.005;

pub struct Eq8 {
    sr: f32,
    v: [f32; BANDS * PER_BAND + 3],
    /// The filters of each band, for each of the two signals filtered.
    f: [[Band; BANDS]; 2],
    /// Which bands run.
    active: [bool; BANDS],
    out: Smooth,
    primed: bool,
    dirty: bool,
}

impl Eq8 {
    pub fn new(sr: f32) -> Self {
        let mut v = [0.0; BANDS * PER_BAND + 3];
        for (x, p) in v.iter_mut().zip(PARAMS.iter()) {
            *x = p.default;
        }
        Eq8 {
            sr,
            v,
            f: [[Band::default(); BANDS]; 2],
            active: [false; BANDS],
            out: Smooth::new(1.0, OUT_TAU_S, sr),
            primed: false,
            dirty: true,
        }
    }

    fn band_type(&self, b: usize) -> u8 {
        self.v[b * PER_BAND + 1].round().clamp(0.0, 7.0) as u8
    }

    fn update(&mut self) {
        let scale = self.v[SCALE];
        for b in 0..BANDS {
            let base = b * PER_BAND;
            let (on, ty, f, gain, q) = (self.v[base] >= 0.5, self.band_type(b), self.v[base + 2], self.v[base + 3] * scale, self.v[base + 4]);
            // A bell or shelf at 0 dB passes the input: it is not run.
            let neutral = matches!(ty, LOW_SHELF | BELL | HIGH_SHELF) && gain == 0.0;
            self.active[b] = on && !neutral;
            for ch in &mut self.f {
                let band = &mut ch[b];
                match ty {
                    LOW_CUT_48 | HIGH_CUT_48 => {
                        // Butterworth sections; the band's Q scales the resonant one, so
                        // Q 0.7071 is the plain Butterworth filter, -3 dB at its frequency.
                        band.n = 4;
                        for (i, s) in band.s.iter_mut().enumerate() {
                            let qi = if i == 3 { Q_BW8[3] * q / std::f32::consts::FRAC_1_SQRT_2 } else { Q_BW8[i] };
                            if ty == LOW_CUT_48 { s.highpass(f, qi, self.sr) } else { s.lowpass(f, qi, self.sr) }
                        }
                    }
                    _ => {
                        band.n = 1;
                        let s = &mut band.s[0];
                        match ty {
                            LOW_CUT_12 => s.highpass(f, q, self.sr),
                            LOW_SHELF => s.lowshelf_q(f, q, gain, self.sr),
                            BELL => s.peaking(f, q, gain, self.sr),
                            NOTCH => s.notch(f, q, self.sr),
                            HIGH_SHELF => s.highshelf_q(f, q, gain, self.sr),
                            _ => s.lowpass(f, q, self.sr),
                        }
                    }
                }
            }
        }
        self.out.target = db_to_lin(self.v[OUTPUT]);
        self.dirty = false;
    }

    #[inline]
    fn filter(&mut self, ch: usize, mut x: f32) -> f32 {
        for (band, &on) in self.f[ch].iter_mut().zip(self.active.iter()) {
            if on {
                x = band.tick(x);
            }
        }
        x
    }
}

impl Device for Eq8 {
    fn set_param(&mut self, index: usize, value: f32) {
        let Some(p) = PARAMS.get(index) else { return };
        let value = p.clamp(value);
        let old = self.v[index];
        self.v[index] = value;
        // A band that changes type, or comes back on, starts from rest; so does a change of
        // the channel, whose filters held another signal.
        let restart = (index < CHANNEL && index % PER_BAND <= 1 && (old - value).abs() >= 0.5) || (index == CHANNEL && (old - value).abs() >= 0.5);
        if restart {
            let bands = if index == CHANNEL { 0..BANDS } else { index / PER_BAND..index / PER_BAND + 1 };
            for ch in &mut self.f {
                for b in &mut ch[bands.clone()] {
                    *b = Band::default();
                }
            }
        }
        self.dirty = true;
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        if self.dirty {
            self.update();
        }
        if !self.primed {
            self.out.snap();
            self.primed = true;
        }
        let apply_out = |out: &mut Smooth, left: &mut [f32], right: &mut [f32]| {
            if out.is_settled() {
                let g = out.target;
                if g != 1.0 {
                    for x in left.iter_mut().chain(right.iter_mut()) {
                        *x *= g;
                    }
                }
            } else {
                for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                    let g = out.tick();
                    *l *= g;
                    *r *= g;
                }
            }
        };
        if !self.active.iter().any(|&a| a) {
            apply_out(&mut self.out, left, right);
            return;
        }
        match self.v[CHANNEL].round() as u8 {
            1 => {
                for x in left.iter_mut() {
                    *x = self.filter(0, *x);
                }
            }
            2 => {
                for x in right.iter_mut() {
                    *x = self.filter(1, *x);
                }
            }
            c @ (3 | 4) => {
                for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                    let (mut m, mut s) = (0.5 * (*l + *r), 0.5 * (*l - *r));
                    if c == 3 { m = self.filter(0, m) } else { s = self.filter(0, s) }
                    *l = m + s;
                    *r = m - s;
                }
            }
            _ => {
                for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                    *l = self.filter(0, *l);
                    *r = self.filter(1, *r);
                }
            }
        }
        apply_out(&mut self.out, left, right);
    }
}
