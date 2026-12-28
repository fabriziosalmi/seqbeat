//! MIDI effects: devices that sit before a track's instrument and turn the notes of its
//! clips into other notes. The chain runs once per engine run:
//!
//! clip notes -> [`finalize`](crate::engine) -> MIDI effect 1 -> ... -> [`Guard`] -> instrument
//!
//! Every stop, launch or chain change puts an all-notes-off marker (CC 123 on the track's
//! channel) into the stream at the run start. Each effect, when the marker reaches it,
//! releases every note it sounds at that offset, forgets its state and passes the marker
//! on; a bypassed effect only forgets. The guard in front of the instrument keeps what the
//! instrument hears balanced whatever the effects do: it drops note-offs for notes that
//! are not sounding, turns a second note-on of a sounding pitch into off-then-on, and on
//! the marker releases everything still sounding. The marker never reaches the instrument.

pub mod arp;
pub mod chord;
pub mod length;
pub mod scale;
pub mod velocity;

use crate::device::MidiEvent;

pub const MAX_MIDI_FX: usize = 4;
/// Events one effect may write in one run.
pub const MIDI_CAP: usize = 2048;
/// All Notes Off, sent as control change 123.
pub const ALL_OFF_CC: u8 = 123;

/// Timing of one run, for MIDI effects.
#[derive(Clone, Copy, Debug)]
pub struct MidiCtx {
    /// Position at the run's first sample, in ticks: the song position on a track that
    /// follows the arrangement, the session clock otherwise. Continuous from one run to
    /// the next except when the song is moved or loops.
    pub tick: f64,
    /// Ticks per sample; 0 while stopped.
    pub tps: f64,
    pub frames: u32,
    pub channel: u8,
}

impl MidiCtx {
    /// Sample of the run that holds `tick` (ticks from the run start), with the rounding
    /// the clip notes use, so that an effect's note and a clip's note on the same tick
    /// land on the same sample.
    pub fn offset(&self, ticks: f64) -> u32 {
        if self.tps <= 0.0 {
            return 0;
        }
        ((ticks / self.tps + 1e-6).floor().max(0.0) as u32).min(self.frames.saturating_sub(1))
    }

    /// The sample of this run that holds `ticks` (from the run start), or None when it
    /// falls in a later run. The same rounding as [`MidiCtx::offset`], so a position is
    /// in exactly one run however the runs are cut.
    pub fn within(&self, ticks: f64) -> Option<u32> {
        if self.tps <= 0.0 {
            return None;
        }
        let s = (ticks / self.tps + 1e-6).floor().max(0.0);
        (s < self.frames as f64).then_some(s as u32)
    }

    pub fn end_tick(&self) -> f64 {
        self.tick + self.frames as f64 * self.tps
    }
}

#[inline]
pub fn is_on(e: &MidiEvent) -> bool {
    e.status & 0xF0 == 0x90 && e.d2 > 0
}

#[inline]
pub fn is_off(e: &MidiEvent) -> bool {
    e.status & 0xF0 == 0x80 || (e.status & 0xF0 == 0x90 && e.d2 == 0)
}

#[inline]
pub fn is_marker(e: &MidiEvent) -> bool {
    e.status & 0xF0 == 0xB0 && e.d1 == ALL_OFF_CC
}

pub fn note_on(ch: u8, offset: u32, pitch: u8, vel: u8) -> MidiEvent {
    MidiEvent { offset, status: 0x90 | (ch & 0x0F), d1: pitch & 0x7F, d2: vel.clamp(1, 127) }
}

pub fn note_off(ch: u8, offset: u32, pitch: u8) -> MidiEvent {
    MidiEvent { offset, status: 0x80 | (ch & 0x0F), d1: pitch & 0x7F, d2: 64 }
}

pub fn marker(ch: u8, offset: u32) -> MidiEvent {
    MidiEvent { offset, status: 0xB0 | (ch & 0x0F), d1: ALL_OFF_CC, d2: 0 }
}

/// A fixed-size event list, allocated once.
pub struct MidiBuf {
    evs: Box<[MidiEvent; MIDI_CAP]>,
    len: usize,
    pub dropped: u64,
}

impl Default for MidiBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiBuf {
    pub fn new() -> Self {
        MidiBuf { evs: Box::new([MidiEvent::default(); MIDI_CAP]), len: 0, dropped: 0 }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn push(&mut self, e: MidiEvent) {
        if self.len < MIDI_CAP {
            self.evs[self.len] = e;
            self.len += 1;
        } else {
            self.dropped += 1;
        }
    }

    pub fn extend(&mut self, evs: &[MidiEvent]) {
        for e in evs {
            self.push(*e);
        }
    }

    pub fn as_slice(&self) -> &[MidiEvent] {
        &self.evs[..self.len]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Stable sort by sample. Events on one sample keep the order they were written in,
    /// which is the order they happen in: a pitch retriggered twice on one sample stays
    /// off, on, off, on. Insertion sort: effects write nearly in order.
    pub fn sort(&mut self) {
        let evs = &mut self.evs[..self.len];
        for i in 1..evs.len() {
            let mut j = i;
            while j > 0 && evs[j - 1].offset > evs[j].offset {
                evs.swap(j - 1, j);
                j -= 1;
            }
        }
    }
}

/// A MIDI effect. `process` runs on the audio thread and must not allocate, lock or
/// block. `input` is in time order, and on one sample in the order things happen (the
/// clip notes come with note-offs first). `out` may be written out of sample order, but
/// on each sample in the order things happen: the chain sorts it by sample only.
pub trait MidiFx: Send {
    fn set_param(&mut self, index: usize, value: f32);
    /// Turns the run's `input` into `out`. On the marker: note-offs at its offset for
    /// every note this effect sounds, then the marker itself, and the state forgotten.
    fn process(&mut self, input: &[MidiEvent], out: &mut MidiBuf, ctx: &MidiCtx);
    /// Forgets every note and pattern position, without output (bypass, marker while
    /// bypassed).
    fn reset(&mut self);
}

/// A MIDI effect as it sits in a track.
pub struct MidiSlot {
    pub kind: crate::device::DeviceKind,
    pub dev: Box<dyn MidiFx>,
    pub on: bool,
}

impl MidiSlot {
    /// A built-in MIDI effect. Panics on a kind that is not one.
    pub fn new(kind: crate::device::DeviceKind) -> Self {
        let dev = kind.create_midi().expect("MIDI effect kind");
        MidiSlot { kind, dev, on: true }
    }

    pub fn set_param(&mut self, index: usize, value: f32) {
        if let Some(info) = self.kind.params().get(index) {
            self.dev.set_param(index, info.clamp(value));
        }
    }
}

/// Bit set over the 128 MIDI pitches.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Pitches([u64; 2]);

impl Pitches {
    #[inline]
    pub fn has(&self, p: u8) -> bool {
        self.0[(p >> 6) as usize & 1] & (1 << (p & 63)) != 0
    }
    #[inline]
    pub fn set(&mut self, p: u8, on: bool) {
        let bit = 1u64 << (p & 63);
        let w = &mut self.0[(p >> 6) as usize & 1];
        if on { *w |= bit } else { *w &= !bit }
    }
    pub fn is_empty(&self) -> bool {
        self.0 == [0, 0]
    }
    pub fn clear(&mut self) {
        self.0 = [0, 0];
    }
}

/// What the instrument hears, kept balanced (see the module doc).
#[derive(Default)]
pub struct Guard {
    pub held: Pitches,
}

impl Guard {
    pub fn run(&mut self, input: &[MidiEvent], out: &mut MidiBuf, ch: u8) {
        for e in input {
            if is_marker(e) {
                for p in 0..128u8 {
                    if self.held.has(p) {
                        out.push(note_off(ch, e.offset, p));
                    }
                }
                self.held.clear();
            } else if is_off(e) {
                if self.held.has(e.d1) {
                    out.push(*e);
                    self.held.set(e.d1, false);
                }
            } else if is_on(e) {
                if self.held.has(e.d1) {
                    out.push(note_off(ch, e.offset, e.d1));
                }
                out.push(*e);
                self.held.set(e.d1, true);
            } else {
                out.push(*e);
            }
        }
    }
}

/// Runs `chain` over `input` and the guard after it; the instrument's events end up in
/// `bufs[2]`. `bufs` are scratch buffers owned by the engine.
pub fn run_chain(input: &[MidiEvent], chain: &mut [Option<MidiSlot>], guard: &mut Guard, bufs: &mut [MidiBuf; 3], ctx: &MidiCtx) {
    let [a, b, out] = bufs;
    a.clear();
    a.extend(input);
    let (mut src, mut dst) = (a, b);
    for slot in chain.iter_mut().flatten() {
        dst.clear();
        if slot.on {
            slot.dev.process(src.as_slice(), dst, ctx);
            dst.sort();
        } else {
            if src.as_slice().iter().any(is_marker) {
                slot.dev.reset();
            }
            dst.extend(src.as_slice());
        }
        std::mem::swap(&mut src, &mut dst);
    }
    out.clear();
    guard.run(src.as_slice(), out, ctx.channel);
}

/// Note fan-out with reference counts, for effects that map one input note to one or
/// more output notes (Chord, Scale). Two inputs that land on the same output pitch
/// share it: the second retriggers it (off, then on), and it ends with the last of them.
pub struct Fan {
    map: [[u8; 5]; 128],
    n: [u8; 128],
    refs: [u8; 128],
}

impl Default for Fan {
    fn default() -> Self {
        Fan { map: [[0; 5]; 128], n: [0; 128], refs: [0; 128] }
    }
}

impl Fan {
    /// Input note `p` sounds `outs` (pitch, velocity), at most five.
    pub fn on(&mut self, p: u8, outs: &[(u8, u8)], ch: u8, offset: u32, out: &mut MidiBuf) {
        let p = p & 0x7F;
        if self.n[p as usize] > 0 {
            self.off(p, ch, offset, out);
        }
        let mut k = 0;
        for &(q, v) in outs.iter().take(5) {
            let q = q & 0x7F;
            if self.map[p as usize][..k].contains(&q) {
                continue;
            }
            if self.refs[q as usize] > 0 {
                out.push(note_off(ch, offset, q));
            }
            out.push(note_on(ch, offset, q, v));
            self.refs[q as usize] = self.refs[q as usize].saturating_add(1);
            self.map[p as usize][k] = q;
            k += 1;
        }
        self.n[p as usize] = k as u8;
    }

    pub fn off(&mut self, p: u8, ch: u8, offset: u32, out: &mut MidiBuf) {
        let p = p & 0x7F;
        for i in 0..self.n[p as usize] as usize {
            let q = self.map[p as usize][i] as usize;
            if self.refs[q] > 0 {
                self.refs[q] -= 1;
                if self.refs[q] == 0 {
                    out.push(note_off(ch, offset, q as u8));
                }
            }
        }
        self.n[p as usize] = 0;
    }

    pub fn all_off(&mut self, ch: u8, offset: u32, out: &mut MidiBuf) {
        for q in 0..128u8 {
            if self.refs[q as usize] > 0 {
                out.push(note_off(ch, offset, q));
            }
        }
        self.reset();
    }

    pub fn reset(&mut self) {
        self.n = [0; 128];
        self.refs = [0; 128];
    }
}

/// Small deterministic generator (xorshift32) for the random choices of the effects.
#[derive(Clone, Copy)]
pub struct Rng(u32);

impl Rng {
    pub const SEED: u32 = 0x9E37_79B9;

    pub fn new() -> Self {
        Rng(Self::SEED)
    }

    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// Uniform in 0..n (n > 0).
    pub fn below(&mut self, n: u32) -> u32 {
        ((self.next_u32() as u64 * n as u64) >> 32) as u32
    }
}

impl Default for Rng {
    fn default() -> Self {
        Self::new()
    }
}
