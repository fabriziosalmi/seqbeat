//! Multiband Dynamics: Linkwitz-Riley crossovers (24 dB per octave) split the signal into
//! low, mid and high bands that sum back flat; each band has an input gain, a compressor
//! or expander above a threshold and another below one, and an output gain.
//!
//! A ratio above 1 pulls the level toward its threshold (above it: downward compression;
//! below it: upward compression), a ratio below 1 pushes it away (expansion). Amount moves
//! every ratio between 1:1 (0%) and its setting (100%); Time scales every attack and
//! release. The level is the band's RMS (its power averaged over 30 ms) or its peak, both
//! channels together; attack and release then move the level in dB, so they do not bias
//! it. Below -80 dBFS the level counts as -80, and upward compression gives at most
//! +24 dB, so it does not lift silence, or a hit after a silence, without end.

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Lr4, db_to_lin, tau_coef};
use std::ffi::CStr;

/// Parameters of one band, from its first: On, Input, Above, Above Ratio, Below, Below
/// Ratio, Attack, Release, Output.
pub const PER_BAND: usize = 9;
pub const SPLIT_LOW: usize = 3 * PER_BAND;
pub const SPLIT_HIGH: usize = SPLIT_LOW + 1;
pub const AMOUNT: usize = SPLIT_LOW + 2;
pub const TIME: usize = SPLIT_LOW + 3;
pub const ENVELOPE: usize = SPLIT_LOW + 4;
pub const KNEE: usize = SPLIT_LOW + 5;
pub const OUTPUT: usize = SPLIT_LOW + 6;
const N: usize = SPLIT_LOW + 7;

/// The ratio knobs' ends: 100:1 stands for infinity.
pub const RATIO_MIN: f32 = 0.5;
pub const RATIO_MAX: f32 = 100.0;
/// Width of the soft knee around each threshold, in dB.
pub const KNEE_DB: f32 = 6.0;
/// The lowest level the detector reports.
pub const FLOOR_DB: f32 = -80.0;
/// The most the dynamics of a band raise it.
pub const MAX_UP_DB: f32 = 24.0;
/// The RMS detector's averaging time.
pub const RMS_S: f32 = 0.03;

static OFF_ON: [&CStr; 2] = [c"Off", c"On"];
static ENVELOPES: [&CStr; 2] = [c"RMS", c"Peak"];
static KNEES: [&CStr; 2] = [c"Hard", c"Soft"];

macro_rules! band {
    ($g:literal) => {
        [
            ParamInfo::new(c"On", $g, 0.0, 1.0, 1.0, Unit::Choice).choices(&OFF_ON),
            ParamInfo::new(c"Input", $g, -24.0, 24.0, 0.0, Unit::Db),
            ParamInfo::new(c"Above", $g, -60.0, 0.0, -10.0, Unit::Db),
            ParamInfo::new(c"Above Ratio", $g, RATIO_MIN, RATIO_MAX, 1.0, Unit::Ratio).log(),
            ParamInfo::new(c"Below", $g, -80.0, 0.0, -40.0, Unit::Db),
            ParamInfo::new(c"Below Ratio", $g, RATIO_MIN, RATIO_MAX, 1.0, Unit::Ratio).log(),
            ParamInfo::new(c"Attack", $g, 0.1, 1000.0, 10.0, Unit::Ms).log(),
            ParamInfo::new(c"Release", $g, 1.0, 3000.0, 100.0, Unit::Ms).log(),
            ParamInfo::new(c"Output", $g, -24.0, 24.0, 0.0, Unit::Db),
        ]
    };
}

const fn flatten(b: [[ParamInfo; PER_BAND]; 3], tail: [ParamInfo; 7]) -> [ParamInfo; N] {
    let mut out = [tail[0]; N];
    let mut i = 0;
    while i < 3 * PER_BAND {
        out[i] = b[i / PER_BAND][i % PER_BAND];
        i += 1;
    }
    let mut j = 0;
    while j < 7 {
        out[SPLIT_LOW + j] = tail[j];
        j += 1;
    }
    out
}

pub static PARAMS: [ParamInfo; N] = flatten(
    [band!(c"Low"), band!(c"Mid"), band!(c"High")],
    [
        ParamInfo::new(c"Low Split", c"Global", 40.0, 1000.0, 120.0, Unit::Hz).log(),
        ParamInfo::new(c"High Split", c"Global", 1000.0, 15_000.0, 2500.0, Unit::Hz).log(),
        ParamInfo::new(c"Amount", c"Global", 0.0, 1.0, 1.0, Unit::Percent),
        ParamInfo::new(c"Time", c"Global", 0.1, 10.0, 1.0, Unit::Percent).log(),
        ParamInfo::new(c"Envelope", c"Global", 0.0, 1.0, 0.0, Unit::Choice).choices(&ENVELOPES),
        ParamInfo::new(c"Knee", c"Global", 0.0, 1.0, 1.0, Unit::Choice).choices(&KNEES),
        ParamInfo::new(c"Output", c"Global", -24.0, 24.0, 0.0, Unit::Db),
    ],
);

/// The crossovers of one channel, as EQ Three's: the low band gets the high split's
/// all-pass so the three bands sum flat.
#[derive(Clone, Copy, Default)]
struct Split {
    lo_lp: Lr4,
    lo_hp: Lr4,
    hi_lp: Lr4,
    hi_hp: Lr4,
    ap_lp: Lr4,
    ap_hp: Lr4,
}

impl Split {
    fn set(&mut self, lf: f32, hf: f32, sr: f32) {
        self.lo_lp.set(false, lf, sr);
        self.lo_hp.set(true, lf, sr);
        self.hi_lp.set(false, hf, sr);
        self.hi_hp.set(true, hf, sr);
        self.ap_lp.set(false, hf, sr);
        self.ap_hp.set(true, hf, sr);
    }

    #[inline]
    fn tick(&mut self, x: f32) -> [f32; 3] {
        let low = self.lo_lp.tick(x);
        let rest = self.lo_hp.tick(x);
        let mid = self.hi_lp.tick(rest);
        let high = self.hi_hp.tick(rest);
        [self.ap_lp.tick(low) + self.ap_hp.tick(low), mid, high]
    }
}

/// One band's settings, worked out from the knobs.
#[derive(Clone, Copy, Default)]
struct Band {
    on: bool,
    input: f32,
    above: f32,
    /// The output's slope against the input above the threshold (1 / ratio, with Amount).
    above_slope: f32,
    below: f32,
    below_slope: f32,
    attack: f32,
    release: f32,
    output: f32,
}

/// Gain in dB for a level `l` in dB: the band's curve, with a soft knee of `knee` dB.
pub fn curve(l: f32, above: f32, above_slope: f32, below: f32, below_slope: f32, knee: f32) -> f32 {
    let mut g = 0.0;
    // Above: past the threshold the level moves `above_slope` dB per dB.
    let d = l - above;
    if knee > 0.0 && d.abs() < knee / 2.0 {
        let x = d + knee / 2.0;
        g += (above_slope - 1.0) * x * x / (2.0 * knee);
    } else if d > 0.0 {
        g += (above_slope - 1.0) * d;
    }
    // Below: under the threshold the level moves `below_slope` dB per dB.
    let d = below - l;
    if knee > 0.0 && d.abs() < knee / 2.0 {
        let x = d + knee / 2.0;
        g -= (below_slope - 1.0) * x * x / (2.0 * knee);
    } else if d > 0.0 {
        g -= (below_slope - 1.0) * d;
    }
    g
}

pub struct Mbd {
    sr: f32,
    v: [f32; N],
    split: [Split; 2],
    band: [Band; 3],
    /// Each band's averaged power (RMS mode) and its level in dB after attack and release.
    power: [f32; 3],
    level: [f32; 3],
    k_rms: f32,
    out: f32,
    dirty: bool,
}

impl Mbd {
    pub fn new(sr: f32) -> Self {
        let mut v = [0.0; N];
        for (x, p) in v.iter_mut().zip(PARAMS.iter()) {
            *x = p.default;
        }
        Mbd {
            sr,
            v,
            split: [Split::default(); 2],
            band: [Band::default(); 3],
            power: [0.0; 3],
            level: [FLOOR_DB; 3],
            k_rms: tau_coef(RMS_S, sr),
            out: 1.0,
            dirty: true,
        }
    }

    fn update(&mut self) {
        let (amount, time) = (self.v[AMOUNT], self.v[TIME]);
        for s in &mut self.split {
            s.set(self.v[SPLIT_LOW], self.v[SPLIT_HIGH], self.sr);
        }
        for (b, band) in self.band.iter_mut().enumerate() {
            let p = &self.v[b * PER_BAND..(b + 1) * PER_BAND];
            let slope = |ratio: f32| 1.0 + (1.0 / ratio - 1.0) * amount;
            *band = Band {
                on: p[0] >= 0.5,
                input: db_to_lin(p[1]),
                above: p[2],
                above_slope: slope(p[3]),
                below: p[4],
                below_slope: slope(p[5]),
                attack: tau_coef(p[6] * 0.001 * time, self.sr),
                release: tau_coef(p[7] * 0.001 * time, self.sr),
                output: db_to_lin(p[8]),
            };
        }
        self.out = db_to_lin(self.v[OUTPUT]);
        self.dirty = false;
    }
}

impl Device for Mbd {
    fn set_param(&mut self, index: usize, value: f32) {
        if let Some(p) = PARAMS.get(index) {
            self.v[index] = p.clamp(value);
            self.dirty = true;
        }
    }

    fn process(&mut self, _events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        if self.dirty {
            self.update();
        }
        let peak = self.v[ENVELOPE] >= 0.5;
        let knee = if self.v[KNEE] >= 0.5 { KNEE_DB } else { 0.0 };
        let floor = db_to_lin(FLOOR_DB).powi(2);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let bl = self.split[0].tick(*l);
            let br = self.split[1].tick(*r);
            let (mut sl, mut sr) = (0.0, 0.0);
            for b in 0..3 {
                let band = self.band[b];
                // A band switched off passes as it is, without its gains.
                if !band.on {
                    sl += bl[b];
                    sr += br[b];
                    continue;
                }
                let (mut a, mut c) = (bl[b] * band.input, br[b] * band.input);
                {
                    let p = if peak {
                        (a * a).max(c * c)
                    } else {
                        let m = &mut self.power[b];
                        let p = 0.5 * (a * a + c * c);
                        *m = p + (*m - p) * self.k_rms;
                        *m
                    };
                    let x = 10.0 * p.max(floor).log10();
                    let lv = &mut self.level[b];
                    let k = if x > *lv { band.attack } else { band.release };
                    *lv = x + (*lv - x) * k;
                    let level = *lv;
                    let g = db_to_lin(curve(level, band.above, band.above_slope, band.below, band.below_slope, knee).min(MAX_UP_DB));
                    a *= g;
                    c *= g;
                }
                sl += a * band.output;
                sr += c * band.output;
            }
            *l = sl * self.out;
            *r = sr * self.out;
        }
    }
}
