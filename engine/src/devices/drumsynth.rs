//! Drum Synth: an analog-style drum synth. Every voice is synthesized, no samples.
//! Notes follow the General MIDI drum map; any MIDI channel.

use std::ffi::CStr;

use crate::device::{Device, MidiEvent, ParamInfo, ProcessCtx, Unit};
use crate::dsp::{Biquad, Rng, TAU, db_to_lin, t60_coef, tau_coef};

pub const LANES: [(&CStr, u8); 8] = [
    (c"Kick", 36),
    (c"Rim", 37),
    (c"Snare", 38),
    (c"Clap", 39),
    (c"Closed Hat", 42),
    (c"Low Tom", 45),
    (c"Open Hat", 46),
    (c"Hi Tom", 48),
];

const KICK: &CStr = c"Kick";
const SNARE: &CStr = c"Snare";
const CLAP: &CStr = c"Clap";
const CH: &CStr = c"Closed Hat";
const OH: &CStr = c"Open Hat";
const LT: &CStr = c"Low Tom";
const HT: &CStr = c"Hi Tom";
const RIM: &CStr = c"Rim";
const BOX: &CStr = c"Box";

use Unit::{Db, Hz, Percent, Seconds};

pub static PARAMS: [ParamInfo; 29] = [
    ParamInfo::new(c"Level", KICK, 0.0, 1.0, 0.9, Percent),
    ParamInfo::new(c"Tune", KICK, 30.0, 120.0, 48.0, Hz).log(),
    ParamInfo::new(c"Decay", KICK, 0.05, 2.0, 0.6, Seconds).log(),
    ParamInfo::new(c"Punch", KICK, 0.0, 1.0, 0.5, Percent),
    ParamInfo::new(c"Drive", KICK, 0.0, 1.0, 0.2, Percent),
    ParamInfo::new(c"Level", SNARE, 0.0, 1.0, 0.7, Percent),
    ParamInfo::new(c"Tune", SNARE, 100.0, 400.0, 185.0, Hz).log(),
    ParamInfo::new(c"Decay", SNARE, 0.05, 1.0, 0.22, Seconds).log(),
    ParamInfo::new(c"Snappy", SNARE, 0.0, 1.0, 0.6, Percent),
    ParamInfo::new(c"Level", CLAP, 0.0, 1.0, 0.7, Percent),
    ParamInfo::new(c"Tone", CLAP, 600.0, 4000.0, 1300.0, Hz).log(),
    ParamInfo::new(c"Decay", CLAP, 0.05, 1.0, 0.3, Seconds).log(),
    ParamInfo::new(c"Level", CH, 0.0, 1.0, 0.5, Percent),
    ParamInfo::new(c"Tone", CH, 3000.0, 12000.0, 7500.0, Hz).log(),
    ParamInfo::new(c"Decay", CH, 0.01, 0.3, 0.05, Seconds).log(),
    ParamInfo::new(c"Level", OH, 0.0, 1.0, 0.45, Percent),
    ParamInfo::new(c"Tone", OH, 3000.0, 12000.0, 7000.0, Hz).log(),
    ParamInfo::new(c"Decay", OH, 0.1, 1.5, 0.45, Seconds).log(),
    ParamInfo::new(c"Level", LT, 0.0, 1.0, 0.7, Percent),
    ParamInfo::new(c"Tune", LT, 50.0, 250.0, 95.0, Hz).log(),
    ParamInfo::new(c"Decay", LT, 0.1, 1.5, 0.45, Seconds).log(),
    ParamInfo::new(c"Level", HT, 0.0, 1.0, 0.7, Percent),
    ParamInfo::new(c"Tune", HT, 80.0, 400.0, 160.0, Hz).log(),
    ParamInfo::new(c"Decay", HT, 0.1, 1.5, 0.35, Seconds).log(),
    ParamInfo::new(c"Level", RIM, 0.0, 1.0, 0.6, Percent),
    ParamInfo::new(c"Tune", RIM, 300.0, 2500.0, 1100.0, Hz).log(),
    ParamInfo::new(c"Decay", RIM, 0.01, 0.2, 0.04, Seconds).log(),
    ParamInfo::new(c"Drive", BOX, 0.0, 1.0, 0.15, Percent),
    ParamInfo::new(c"Level", BOX, -24.0, 6.0, 0.0, Db),
];

/// Below this an envelope counts as finished and the voice stops computing.
const SILENCE: f32 = 1e-4;

#[inline]
fn wrap(p: f32) -> f32 {
    if p >= 1.0 { p - 1.0 } else { p }
}

#[inline]
fn shape(x: f32, amount: f32) -> f32 {
    if amount <= 0.0 {
        return x;
    }
    let g = 1.0 + amount * 8.0;
    (x * g).tanh() / g.tanh()
}

struct Kick {
    sr: f32,
    level: f32,
    tune: f32,
    decay: f32,
    punch: f32,
    drive: f32,
    phase: f32,
    amp: f32,
    amp_k: f32,
    pitch: f32,
    pitch_k: f32,
    click: f32,
    click_k: f32,
}

impl Kick {
    fn new(sr: f32) -> Self {
        Kick {
            sr,
            level: 0.9,
            tune: 48.0,
            decay: 0.6,
            punch: 0.5,
            drive: 0.2,
            phase: 0.0,
            amp: 0.0,
            amp_k: t60_coef(0.6, sr),
            pitch: 0.0,
            pitch_k: tau_coef(0.022, sr),
            click: 0.0,
            click_k: tau_coef(0.0015, sr),
        }
    }

    fn trigger(&mut self, v: f32) {
        self.phase = 0.0;
        self.amp = v;
        self.pitch = 1.0;
        self.click = v;
    }

    #[inline]
    fn tick(&mut self, rng: &mut Rng) -> f32 {
        if self.amp < SILENCE {
            return 0.0;
        }
        let f = self.tune * (1.0 + self.punch * 5.0 * self.pitch);
        self.phase = wrap(self.phase + f / self.sr);
        let mut s = (TAU * self.phase).sin() * self.amp;
        s += rng.tick() * self.click * 0.25 * self.punch;
        self.amp *= self.amp_k;
        self.pitch *= self.pitch_k;
        self.click *= self.click_k;
        shape(s, self.drive) * self.level
    }
}

struct Snare {
    sr: f32,
    level: f32,
    tune: f32,
    snappy: f32,
    p1: f32,
    p2: f32,
    pitch: f32,
    pitch_k: f32,
    tone_amp: f32,
    tone_k: f32,
    noise_amp: f32,
    noise_k: f32,
    hp: Biquad,
    lp: Biquad,
}

impl Snare {
    fn new(sr: f32) -> Self {
        let mut hp = Biquad::default();
        hp.highpass(1500.0, 0.7, sr);
        let mut lp = Biquad::default();
        lp.lowpass(10_000.0, 0.7, sr);
        Snare {
            sr,
            level: 0.7,
            tune: 185.0,
            snappy: 0.6,
            p1: 0.0,
            p2: 0.0,
            pitch: 0.0,
            pitch_k: tau_coef(0.012, sr),
            tone_amp: 0.0,
            tone_k: 0.0,
            noise_amp: 0.0,
            noise_k: 0.0,
            hp,
            lp,
        }
    }

    fn set_decay(&mut self, d: f32) {
        self.tone_k = t60_coef(d * 0.6, self.sr);
        self.noise_k = t60_coef(d, self.sr);
    }

    fn trigger(&mut self, v: f32) {
        self.p1 = 0.0;
        self.p2 = 0.0;
        self.pitch = 1.0;
        self.tone_amp = v;
        self.noise_amp = v;
    }

    #[inline]
    fn tick(&mut self, rng: &mut Rng) -> f32 {
        if self.tone_amp < SILENCE && self.noise_amp < SILENCE {
            return 0.0;
        }
        let f = self.tune * (1.0 + 0.4 * self.pitch);
        self.p1 = wrap(self.p1 + f / self.sr);
        self.p2 = wrap(self.p2 + f * 1.52 / self.sr);
        let tone = ((TAU * self.p1).sin() * 0.65 + (TAU * self.p2).sin() * 0.35) * self.tone_amp;
        let noise = self.lp.tick(self.hp.tick(rng.tick())) * self.noise_amp;
        self.pitch *= self.pitch_k;
        self.tone_amp *= self.tone_k;
        self.noise_amp *= self.noise_k;
        (tone * (1.0 - self.snappy * 0.6) + noise * self.snappy * 1.4) * self.level
    }
}

struct Clap {
    level: f32,
    vel: f32,
    t: u32,
    interval: u32,
    active: bool,
    env: f32,
    env_k: f32,
    burst_k: f32,
    tail_k: f32,
    bp: Biquad,
}

impl Clap {
    fn new(sr: f32) -> Self {
        Clap {
            level: 0.7,
            vel: 0.0,
            t: 0,
            interval: (0.011 * sr) as u32,
            active: false,
            env: 0.0,
            env_k: 0.0,
            burst_k: t60_coef(0.03, sr),
            tail_k: t60_coef(0.3, sr),
            bp: Biquad::default(),
        }
    }

    fn trigger(&mut self, v: f32) {
        self.t = 0;
        self.vel = v;
        self.env = v;
        self.env_k = self.burst_k;
        self.active = true;
    }

    #[inline]
    fn tick(&mut self, rng: &mut Rng) -> f32 {
        if !self.active {
            return 0.0;
        }
        let i = self.interval;
        if self.t == i || self.t == 2 * i {
            self.env = self.vel;
        } else if self.t == 3 * i {
            self.env = self.vel * 0.85;
            self.env_k = self.tail_k;
        }
        let s = self.bp.tick(rng.tick()) * self.env * 3.5;
        self.env *= self.env_k;
        self.t = self.t.saturating_add(1);
        if self.t > 3 * i && self.env < SILENCE {
            self.active = false;
        }
        s * self.level
    }
}

const HAT_BASE: f32 = 317.0;
const HAT_RATIOS: [f32; 6] = [1.0, 1.4471, 1.6170, 1.9265, 2.5028, 2.6637];

struct Hat {
    sr: f32,
    level: f32,
    decay: f32,
    phases: [f32; 6],
    incs: [f32; 6],
    amp: f32,
    amp_k: f32,
    choke_k: f32,
    bp: Biquad,
    hp: Biquad,
}

impl Hat {
    fn new(sr: f32) -> Self {
        let mut incs = [0.0; 6];
        for (i, r) in HAT_RATIOS.iter().enumerate() {
            incs[i] = HAT_BASE * r / sr;
        }
        Hat {
            sr,
            level: 0.5,
            decay: 0.05,
            phases: [0.0, 0.13, 0.29, 0.41, 0.57, 0.83],
            incs,
            amp: 0.0,
            amp_k: 0.0,
            choke_k: t60_coef(0.012, sr),
            bp: Biquad::default(),
            hp: Biquad::default(),
        }
    }

    fn set_tone(&mut self, f: f32) {
        self.bp.bandpass(f * 1.2, 0.8, self.sr);
        self.hp.highpass(f, 0.7, self.sr);
    }

    fn trigger(&mut self, v: f32) {
        self.amp = v;
        self.amp_k = t60_coef(self.decay, self.sr);
    }

    fn choke(&mut self) {
        self.amp_k = self.choke_k;
    }

    #[inline]
    fn tick(&mut self, rng: &mut Rng) -> f32 {
        if self.amp < SILENCE {
            return 0.0;
        }
        let mut sq = 0.0;
        for i in 0..6 {
            self.phases[i] = wrap(self.phases[i] + self.incs[i]);
            sq += if self.phases[i] < 0.5 { 1.0 } else { -1.0 };
        }
        let src = sq / 6.0 * 0.7 + rng.tick() * 0.3;
        let y = self.hp.tick(self.bp.tick(src));
        self.amp *= self.amp_k;
        y * self.amp * self.level * 2.0
    }
}

struct Tom {
    sr: f32,
    level: f32,
    tune: f32,
    phase: f32,
    amp: f32,
    amp_k: f32,
    pitch: f32,
    pitch_k: f32,
    noise: f32,
    noise_k: f32,
}

impl Tom {
    fn new(sr: f32, tune: f32) -> Self {
        Tom {
            sr,
            level: 0.7,
            tune,
            phase: 0.0,
            amp: 0.0,
            amp_k: 0.0,
            pitch: 0.0,
            pitch_k: tau_coef(0.05, sr),
            noise: 0.0,
            noise_k: tau_coef(0.01, sr),
        }
    }

    fn trigger(&mut self, v: f32) {
        self.phase = 0.0;
        self.amp = v;
        self.pitch = 1.0;
        self.noise = v;
    }

    #[inline]
    fn tick(&mut self, rng: &mut Rng) -> f32 {
        if self.amp < SILENCE {
            return 0.0;
        }
        let f = self.tune * (1.0 + 0.8 * self.pitch);
        self.phase = wrap(self.phase + f / self.sr);
        let s = (TAU * self.phase).sin() * self.amp + rng.tick() * self.noise * 0.08;
        self.amp *= self.amp_k;
        self.pitch *= self.pitch_k;
        self.noise *= self.noise_k;
        s * self.level
    }
}

struct Rim {
    sr: f32,
    level: f32,
    tune: f32,
    p1: f32,
    p2: f32,
    amp: f32,
    amp_k: f32,
    hp: Biquad,
}

impl Rim {
    fn new(sr: f32) -> Self {
        let mut hp = Biquad::default();
        hp.highpass(500.0, 0.7, sr);
        Rim { sr, level: 0.6, tune: 1100.0, p1: 0.0, p2: 0.0, amp: 0.0, amp_k: 0.0, hp }
    }

    fn trigger(&mut self, v: f32) {
        self.p1 = 0.0;
        self.p2 = 0.0;
        self.amp = v;
    }

    #[inline]
    fn tick(&mut self) -> f32 {
        if self.amp < SILENCE {
            return 0.0;
        }
        self.p1 = wrap(self.p1 + self.tune / self.sr);
        self.p2 = wrap(self.p2 + self.tune * 1.53 / self.sr);
        let s = (TAU * self.p1).sin() * 0.6 + (TAU * self.p2).sin() * 0.4;
        let y = shape(self.hp.tick(s), 0.3) * self.amp;
        self.amp *= self.amp_k;
        y * self.level
    }
}

pub struct DrumSynth {
    sr: f32,
    rng: Rng,
    kick: Kick,
    snare: Snare,
    clap: Clap,
    ch: Hat,
    oh: Hat,
    lt: Tom,
    ht: Tom,
    rim: Rim,
    drive: f32,
    out: f32,
}

impl DrumSynth {
    pub fn new(sr: f32) -> Self {
        DrumSynth {
            sr,
            rng: Rng::new(0x5eed_beef),
            kick: Kick::new(sr),
            snare: Snare::new(sr),
            clap: Clap::new(sr),
            ch: Hat::new(sr),
            oh: Hat::new(sr),
            lt: Tom::new(sr, 95.0),
            ht: Tom::new(sr, 160.0),
            rim: Rim::new(sr),
            drive: 0.15,
            out: 1.0,
        }
    }
}

impl Device for DrumSynth {
    fn set_param(&mut self, index: usize, v: f32) {
        let sr = self.sr;
        match index {
            0 => self.kick.level = v,
            1 => self.kick.tune = v,
            2 => {
                self.kick.decay = v;
                self.kick.amp_k = t60_coef(v, sr);
            }
            3 => self.kick.punch = v,
            4 => self.kick.drive = v,
            5 => self.snare.level = v,
            6 => self.snare.tune = v,
            7 => self.snare.set_decay(v),
            8 => self.snare.snappy = v,
            9 => self.clap.level = v,
            10 => self.clap.bp.bandpass(v, 1.2, sr),
            11 => self.clap.tail_k = t60_coef(v, sr),
            12 => self.ch.level = v,
            13 => self.ch.set_tone(v),
            14 => self.ch.decay = v,
            15 => self.oh.level = v,
            16 => self.oh.set_tone(v),
            17 => self.oh.decay = v,
            18 => self.lt.level = v,
            19 => self.lt.tune = v,
            20 => self.lt.amp_k = t60_coef(v, sr),
            21 => self.ht.level = v,
            22 => self.ht.tune = v,
            23 => self.ht.amp_k = t60_coef(v, sr),
            24 => self.rim.level = v,
            25 => self.rim.tune = v,
            26 => self.rim.amp_k = t60_coef(v, sr),
            27 => self.drive = v,
            28 => self.out = db_to_lin(v),
            _ => {}
        }
    }

    fn process(&mut self, events: &[MidiEvent], left: &mut [f32], right: &mut [f32], _ctx: &ProcessCtx) {
        let n = left.len();
        let mut at = 0;
        let mut ev = events.iter().peekable();
        while at < n {
            while let Some(e) = ev.next_if(|e| e.offset as usize <= at) {
                if e.is_note_on() {
                    self.note_on(e.d1, e.d2 as f32 / 127.0);
                }
            }
            let end = ev.peek().map_or(n, |e| (e.offset as usize).clamp(at + 1, n));
            self.render(&mut left[at..end], &mut right[at..end]);
            at = end;
        }
    }
}

impl DrumSynth {
    fn note_on(&mut self, pitch: u8, v: f32) {
        match pitch {
            36 => self.kick.trigger(v),
            37 => self.rim.trigger(v),
            38 => self.snare.trigger(v),
            39 => self.clap.trigger(v),
            42 => {
                self.oh.choke();
                self.ch.trigger(v);
            }
            45 => self.lt.trigger(v),
            46 => self.oh.trigger(v),
            48 => self.ht.trigger(v),
            _ => {}
        }
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let rng = &mut self.rng;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let s = self.kick.tick(rng)
                + self.snare.tick(rng)
                + self.clap.tick(rng)
                + self.ch.tick(rng)
                + self.oh.tick(rng)
                + self.lt.tick(rng)
                + self.ht.tick(rng)
                + self.rim.tick();
            let y = shape(s, self.drive) * self.out;
            *l += y;
            *r += y;
        }
    }
}
