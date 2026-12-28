//! The device interface shared by instruments, audio effects and hosted plugins.

use std::ffi::CStr;

use crate::devices::{autofilter, compressor, crusher, delay, drive, drumbuss, drumsynth, eq3, eq8, filter, limiter, mbd, reverb, saturator, utility};
use crate::midi::{MidiFx, arp, chord, length, scale, velocity};

/// Transport and timing for one render call. Positions are in quarter notes (PPQ).
#[derive(Clone, Copy, Debug)]
pub struct ProcessCtx {
    pub sr: f32,
    pub bpm: f32,
    pub playing: bool,
    /// Song position at the first sample of this call.
    pub ppq: f64,
    /// Position of the bar that contains `ppq` (4/4).
    pub bar_ppq: f64,
    /// Song position in samples at the current tempo.
    pub sample_pos: f64,
    pub loop_on: bool,
    pub loop_start_ppq: f64,
    pub loop_end_ppq: f64,
}

impl ProcessCtx {
    pub fn stopped(sr: f32, bpm: f32) -> Self {
        ProcessCtx { sr, bpm, playing: false, ppq: 0.0, bar_ppq: 0.0, sample_pos: 0.0, loop_on: false, loop_start_ppq: 0.0, loop_end_ppq: 0.0 }
    }
}

/// A MIDI channel message placed at a sample offset inside the current buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MidiEvent {
    pub offset: u32,
    pub status: u8,
    pub d1: u8,
    pub d2: u8,
}

impl MidiEvent {
    pub fn is_note_on(&self) -> bool {
        self.status & 0xF0 == 0x90 && self.d2 > 0
    }
}

/// An instrument, an audio effect or a hosted plugin. `process` runs on the audio
/// thread and must not allocate, free, lock or block. Instruments write into the
/// (zeroed) buffers; effects transform them in place. `events` are sorted by offset.
pub trait Device: Send {
    fn set_param(&mut self, _index: usize, _value: f32) {}
    fn process(&mut self, events: &[MidiEvent], left: &mut [f32], right: &mut [f32], ctx: &ProcessCtx);
    /// How many frames late the output comes (see [`crate::pdc`]). Read on the audio
    /// thread every run: it must be cheap and must not block.
    fn latency(&self) -> u32 {
        0
    }
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    None = 0,
    Percent = 1,
    Db = 2,
    Hz = 3,
    Ms = 4,
    Seconds = 5,
    Steps = 6,
    Ratio = 7,
    Choice = 8,
    Bits = 9,
    Factor = 10,
    /// Signed semitones, 0 shown as such.
    Semitones = 11,
    /// A plain whole number.
    Count = 12,
    /// An angle in degrees.
    Degrees = 13,
}

#[derive(Clone, Copy, Debug)]
pub struct ParamInfo {
    pub name: &'static CStr,
    pub group: &'static CStr,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: Unit,
    /// Knob moves on a logarithmic scale (frequencies, times).
    pub log: bool,
    pub choices: &'static [&'static CStr],
}

impl ParamInfo {
    pub const fn new(name: &'static CStr, group: &'static CStr, min: f32, max: f32, default: f32, unit: Unit) -> Self {
        ParamInfo { name, group, min, max, default, unit, log: false, choices: &[] }
    }

    pub const fn log(mut self) -> Self {
        self.log = true;
        self
    }

    pub const fn choices(mut self, choices: &'static [&'static CStr]) -> Self {
        self.choices = choices;
        self
    }

    pub fn clamp(&self, v: f32) -> f32 {
        if v.is_finite() { v.clamp(self.min, self.max) } else { self.default }
    }
}

/// Built-in devices. Hosted plugins use [`DeviceKind::Plugin`], which is not in the catalog.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    DrumSynth = 0,
    Eq3 = 1,
    Filter = 2,
    Drive = 3,
    Compressor = 4,
    Delay = 5,
    Reverb = 6,
    Crusher = 7,
    Arpeggiator = 8,
    Chord = 9,
    Scale = 10,
    NoteLength = 11,
    Velocity = 12,
    Limiter = 13,
    Utility = 14,
    Saturator = 15,
    DrumBuss = 16,
    AutoFilter = 17,
    EqEight = 18,
    MultibandDynamics = 19,
    Plugin = 100,
}

impl DeviceKind {
    /// The built-in catalog, in browser order.
    /// Indexed by kind number: new kinds go at the end, since project files store it.
    pub const ALL: [DeviceKind; 20] = [
        DeviceKind::DrumSynth,
        DeviceKind::Eq3,
        DeviceKind::Filter,
        DeviceKind::Drive,
        DeviceKind::Compressor,
        DeviceKind::Delay,
        DeviceKind::Reverb,
        DeviceKind::Crusher,
        DeviceKind::Arpeggiator,
        DeviceKind::Chord,
        DeviceKind::Scale,
        DeviceKind::NoteLength,
        DeviceKind::Velocity,
        DeviceKind::Limiter,
        DeviceKind::Utility,
        DeviceKind::Saturator,
        DeviceKind::DrumBuss,
        DeviceKind::AutoFilter,
        DeviceKind::EqEight,
        DeviceKind::MultibandDynamics,
    ];

    pub fn from_u32(v: u32) -> Option<Self> {
        Self::ALL.get(v as usize).copied()
    }

    pub fn name(self) -> &'static CStr {
        match self {
            DeviceKind::DrumSynth => c"Drum Synth",
            DeviceKind::Eq3 => c"EQ Three",
            DeviceKind::Filter => c"Filter",
            DeviceKind::Drive => c"Drive",
            DeviceKind::Compressor => c"Compressor",
            DeviceKind::Delay => c"Delay",
            DeviceKind::Reverb => c"Reverb",
            DeviceKind::Crusher => c"Crusher",
            DeviceKind::Arpeggiator => c"Arpeggiator",
            DeviceKind::Chord => c"Chord",
            DeviceKind::Scale => c"Scale",
            DeviceKind::NoteLength => c"Note Length",
            DeviceKind::Velocity => c"Velocity",
            DeviceKind::Limiter => c"Limiter",
            DeviceKind::Utility => c"Utility",
            DeviceKind::Saturator => c"Saturator",
            DeviceKind::DrumBuss => c"Drum Buss",
            DeviceKind::AutoFilter => c"Auto Filter",
            DeviceKind::EqEight => c"EQ Eight",
            DeviceKind::MultibandDynamics => c"Multiband Dynamics",
            DeviceKind::Plugin => c"Plugin",
        }
    }

    pub fn is_instrument(self) -> bool {
        matches!(self, DeviceKind::DrumSynth)
    }

    /// A MIDI effect: it goes before a MIDI track's instrument, see [`crate::midi`].
    pub fn is_midi(self) -> bool {
        matches!(self, DeviceKind::Arpeggiator | DeviceKind::Chord | DeviceKind::Scale | DeviceKind::NoteLength | DeviceKind::Velocity)
    }

    pub fn params(self) -> &'static [ParamInfo] {
        match self {
            DeviceKind::DrumSynth => &drumsynth::PARAMS,
            DeviceKind::Eq3 => &eq3::PARAMS,
            DeviceKind::Filter => &filter::PARAMS,
            DeviceKind::Drive => &drive::PARAMS,
            DeviceKind::Compressor => &compressor::PARAMS,
            DeviceKind::Delay => &delay::PARAMS,
            DeviceKind::Reverb => &reverb::PARAMS,
            DeviceKind::Crusher => &crusher::PARAMS,
            DeviceKind::Arpeggiator => &arp::PARAMS,
            DeviceKind::Chord => &chord::PARAMS,
            DeviceKind::Scale => &scale::PARAMS,
            DeviceKind::NoteLength => &length::PARAMS,
            DeviceKind::Velocity => &velocity::PARAMS,
            DeviceKind::Limiter => &limiter::PARAMS,
            DeviceKind::Utility => &utility::PARAMS,
            DeviceKind::Saturator => &saturator::PARAMS,
            DeviceKind::DrumBuss => &drumbuss::PARAMS,
            DeviceKind::AutoFilter => &autofilter::PARAMS,
            DeviceKind::EqEight => &eq8::PARAMS,
            DeviceKind::MultibandDynamics => &mbd::PARAMS,
            DeviceKind::Plugin => &[],
        }
    }

    /// Named drum lanes (name, MIDI note) for instruments that have them.
    pub fn lanes(self) -> &'static [(&'static CStr, u8)] {
        match self {
            DeviceKind::DrumSynth => &drumsynth::LANES,
            _ => &[],
        }
    }

    /// Allocates a built-in MIDI effect with every parameter at its default. Off the
    /// audio thread. None for any other kind.
    pub fn create_midi(self) -> Option<Box<dyn MidiFx>> {
        let mut d: Box<dyn MidiFx> = match self {
            DeviceKind::Arpeggiator => Box::new(arp::Arpeggiator::new()),
            DeviceKind::Chord => Box::new(chord::Chord::new()),
            DeviceKind::Scale => Box::new(scale::Scale::new()),
            DeviceKind::NoteLength => Box::new(length::NoteLength::new()),
            DeviceKind::Velocity => Box::new(velocity::Velocity::new()),
            _ => return None,
        };
        for (i, p) in self.params().iter().enumerate() {
            d.set_param(i, p.default);
        }
        Some(d)
    }

    /// Allocates a built-in instrument or audio effect with every parameter at its
    /// default. Off the audio thread. None for a plugin or a MIDI effect.
    pub fn create(self, sr: f32) -> Option<Box<dyn Device>> {
        let mut d: Box<dyn Device> = match self {
            DeviceKind::DrumSynth => Box::new(drumsynth::DrumSynth::new(sr)),
            DeviceKind::Eq3 => Box::new(eq3::Eq3::new(sr)),
            DeviceKind::Filter => Box::new(filter::Filter::new(sr)),
            DeviceKind::Drive => Box::new(drive::Drive::new(sr)),
            DeviceKind::Compressor => Box::new(compressor::Compressor::new(sr)),
            DeviceKind::Delay => Box::new(delay::Delay::new(sr)),
            DeviceKind::Reverb => Box::new(reverb::Reverb::new(sr)),
            DeviceKind::Crusher => Box::new(crusher::Crusher::new(sr)),
            DeviceKind::Limiter => Box::new(limiter::Limiter::new(sr)),
            DeviceKind::Utility => Box::new(utility::Utility::new(sr)),
            DeviceKind::Saturator => Box::new(saturator::Saturator::new()),
            DeviceKind::DrumBuss => Box::new(drumbuss::DrumBuss::new(sr)),
            DeviceKind::AutoFilter => Box::new(autofilter::AutoFilter::new(sr)),
            DeviceKind::EqEight => Box::new(eq8::Eq8::new(sr)),
            DeviceKind::MultibandDynamics => Box::new(mbd::Mbd::new(sr)),
            DeviceKind::Plugin
            | DeviceKind::Arpeggiator
            | DeviceKind::Chord
            | DeviceKind::Scale
            | DeviceKind::NoteLength
            | DeviceKind::Velocity => return None,
        };
        for (i, p) in self.params().iter().enumerate() {
            d.set_param(i, p.default);
        }
        Some(d)
    }
}

/// A device as it sits in a track.
pub struct DeviceSlot {
    pub kind: DeviceKind,
    pub is_instrument: bool,
    pub dev: Box<dyn Device>,
    pub on: bool,
}

impl DeviceSlot {
    /// A built-in instrument or audio effect. Panics on [`DeviceKind::Plugin`] (use
    /// [`DeviceSlot::plugin`]) and on a MIDI effect (use [`crate::midi::MidiSlot`]).
    pub fn new(kind: DeviceKind, sr: f32) -> Self {
        let dev = kind.create(sr).expect("built-in device kind");
        DeviceSlot { kind, is_instrument: kind.is_instrument(), dev, on: true }
    }

    pub fn plugin(dev: Box<dyn Device>, is_instrument: bool) -> Self {
        DeviceSlot { kind: DeviceKind::Plugin, is_instrument, dev, on: true }
    }

    /// The device's latency, 0 when it is switched off (the engine skips it).
    pub fn latency(&self) -> u32 {
        if self.on { self.dev.latency() } else { 0 }
    }

    pub fn set_param(&mut self, index: usize, value: f32) {
        if let Some(info) = self.kind.params().get(index) {
            self.dev.set_param(index, info.clamp(value));
        }
    }
}
