//! Transport, session and arrangement playback of MIDI clips, device chains and the mixer.
//!
//! Time is counted in ticks, [`PPQ`] per quarter note. Two clocks run while playing:
//! `song`, the arrangement position (it jumps on locate and loop), and `clock`, a
//! monotonic session clock that starts at the song position on play. Session launches
//! are quantized to the bar on `clock`. Each render run is split at bar boundaries and
//! at the loop end, so launches and loop jumps land on the exact sample; inside a run,
//! notes become MIDI events with sample offsets, and audio clips are read sample by
//! sample from buffers decoded and resampled off the audio thread.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::device::{DeviceKind, DeviceSlot, MidiEvent, ProcessCtx};
use crate::dsp::tau_coef;
use crate::midi::{Guard, MAX_MIDI_FX, MidiBuf, MidiCtx, MidiSlot};
use crate::stretch::{At, Input, Seam, Stretcher};
pub use crate::stream::{Request, StreamSource, Streamer, Window, WINDOWS_PER_TRACK, WINDOW_FRAMES};

pub const MAX_TRACKS: usize = 16;
/// Bus index of the master track (effect chain, no instrument, no clips).
pub const MASTER: usize = MAX_TRACKS;
/// Return tracks: effect chains fed by the tracks' sends, summed into the master.
pub const MAX_RETURNS: usize = 8;
/// Bus index of the first return track.
pub const RETURN0: usize = MASTER + 1;
pub const NUM_BUSES: usize = RETURN0 + MAX_RETURNS;
pub const MAX_SCENES: usize = 512;
/// Clip slots per track: the first [`MAX_SCENES`] are the session slots, the rest a pool
/// that holds the arrangement's own clips (copies, independent of the session).
pub const MAX_SLOTS: usize = MAX_SCENES + MAX_ARR;
/// Fade applied before an audio clip ends or loops, in output frames, to avoid clicks.
pub const AUDIO_FADE: f64 = 64.0;
pub const MAX_FX: usize = 8;
pub const MAX_ARR: usize = 256;
pub const MAX_NOTES: usize = 4096;
pub const PPQ: u32 = 960;
pub const STEP_TICKS: u32 = PPQ / 4;
pub const BAR_TICKS: u32 = PPQ * 4;
/// Largest internal render block. Host callbacks larger than this are split.
pub const BLOCK: usize = 256;
pub const CMD_CAPACITY: usize = 8192;
pub const GARBAGE_CAPACITY: usize = 1024;
/// Raw note events gathered per track per run.
pub const MAX_EVENTS: usize = 512;
/// The master limiter keeps every output sample at or below this (-0.3 dBFS).
pub const LIMIT: f32 = 0.966_051;
const EPS: f64 = 1e-6;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub start: u32,
    pub len: u32,
    pub pitch: u8,
    pub vel: u8,
    pub _pad: [u8; 2],
}

impl Note {
    pub fn new(start: u32, len: u32, pitch: u8, vel: u8) -> Self {
        Note { start, len, pitch, vel, _pad: [0; 2] }
    }
}

/// Decoded audio at the engine sample rate, shared by every clip that uses it. The
/// engine never drops the last reference: clips go back through the garbage queue.
#[derive(Debug, PartialEq)]
pub struct Sample {
    pub l: Vec<f32>,
    pub r: Vec<f32>,
}

impl Sample {
    /// Builds a stereo sample; a missing or shorter right channel copies the left one.
    pub fn new(l: &[f32], r: Option<&[f32]>) -> Arc<Sample> {
        let r = match r {
            Some(r) if r.len() == l.len() => r.to_vec(),
            _ => l.to_vec(),
        };
        let clean = |v: Vec<f32>| v.into_iter().map(|x| if x.is_finite() { x.clamp(-4.0, 4.0) } else { 0.0 }).collect();
        Arc::new(Sample { l: clean(l.to_vec()), r: clean(r) })
    }

    pub fn frames(&self) -> usize {
        self.l.len().min(self.r.len())
    }
}

/// Audio of a clip: decoded in memory at the engine rate, or streamed from disk at
/// the file's rate.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioData {
    Resident(Arc<Sample>),
    Streamed(Arc<StreamSource>),
}

/// Optional Session follow action executed when a clip reaches `follow_after_ticks`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FollowAction {
    #[default]
    None = 0,
    Next = 1,
    Previous = 2,
    First = 3,
    Stop = 4,
    Any = 5,
    Again = 6,
}

/// A clip: MIDI notes, or audio when `audio` is set. Built off the audio thread; never
/// resized inside the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub len: u32,
    pub notes: Vec<Note>,
    pub audio: Option<AudioData>,
    /// Linear gain of an audio clip.
    pub gain: f32,
    /// Audio clip: false plays the sample at its own speed from the clip start; true
    /// re-pitches it so that the whole sample fills the clip length.
    pub fit: bool,
    /// Audio clip: where a launch starts, where the loop goes back to, and how clip
    /// ticks map to the file.
    pub region: Region,
    /// Audio clip in beats mode: the file cut into slices that each play at the file's
    /// own speed. Empty plays the file through the region's mapping.
    pub slices: Slices,
    /// Audio clip in Complex mode: the file is time-stretched to the warp instead of
    /// re-pitched (see [`crate::stretch`]). Needs warp markers and no slices.
    pub stretch: Option<Stretch>,
    /// Optional Session follow action triggered after `follow_after_ticks` (or `len` if 0).
    pub follow_action: FollowAction,
    pub follow_after_ticks: u32,
}

/// Complex mode: the attacks of the file, in seconds, ascending. At each the stretch
/// starts its phases again so the attack keeps its shape. `slope` is the warp's seconds
/// per tick when every segment has the same one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stretch {
    pub attacks: Vec<f64>,
    pub slope: Option<f64>,
}

/// A clip in Complex mode whose warp runs within this fraction of the tempo plays the
/// file directly, as the import counts a clip at the set's tempo.
pub const AT_TEMPO: f64 = 5e-4;

/// Seconds per tick of `warp` when all its segments have the same.
fn uniform_slope(warp: &[(f64, f64)]) -> Option<f64> {
    let slope = |a: &(f64, f64), b: &(f64, f64)| (b.1 - a.1) / (b.0 - a.0);
    let first = slope(warp.first()?, warp.get(1)?);
    warp.windows(2).all(|w| (slope(&w[0], &w[1]) - first).abs() <= first.abs() * 1e-9).then_some(first)
}

/// What a slice does when its audio ends before the next slice starts (a clip slower
/// than its file).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SliceLoop {
    /// Fades out and stays silent.
    #[default]
    Off,
    /// Plays the second half of the slice again and again.
    Forward,
    /// Plays the second half of the slice backwards and forwards.
    BackAndForth,
}

/// Beats mode: slice `i` starts at clip tick `at[i].0` from file second `at[i].1`
/// and plays at the file's own speed until slice `i + 1` starts, so each beat keeps its
/// attack and its length whatever the tempo. Consecutive slices crossfade over
/// [`SLICE_FADE`] output frames.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slices {
    pub at: Vec<(f64, f64)>,
    pub looping: SliceLoop,
}

/// Output frames over which one slice hands over to the next, or to its own loop.
pub const SLICE_FADE: f64 = 128.0;

/// Most reads of the file one output frame can take: two slices crossfading, each
/// crossfading over its own loop point.
pub const MAX_READS: usize = 4;

/// One read of the file for an output frame: at file frame `pos`, moving `speed` file
/// frames per output frame, weighted `gain`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Read {
    pub pos: f64,
    pub speed: f64,
    pub gain: f32,
}

/// Where an audio clip plays in its file. Positions are clip ticks: a launch starts at
/// `start` and plays to the clip length; then the clip goes back to `loop_start` and
/// loops to the clip length, or, when `one_shot`, ends and its track stops.
///
/// With `warp` empty, clip tick 0 is the first file frame and the file plays at its own
/// speed (or fills the clip with `fit`). Otherwise `warp` holds at least two markers
/// (clip tick, seconds into the file), ticks strictly ascending: the file follows them,
/// re-pitched, and the first or last segment extends past the ends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region {
    pub start: u32,
    pub loop_start: u32,
    pub one_shot: bool,
    pub warp: Vec<(f64, f64)>,
}

impl Region {
    /// Seconds into the file at clip tick `x`, and seconds per tick there. `None`
    /// without warp markers.
    #[inline]
    fn warp_at(&self, x: f64) -> Option<(f64, f64)> {
        let w = &self.warp;
        if w.len() < 2 {
            return None;
        }
        let i = w.partition_point(|m| m.0 <= x).clamp(1, w.len() - 1);
        let (a, b) = (w[i - 1], w[i]);
        let slope = (b.1 - a.1) / (b.0 - a.0);
        Some((a.1 + (x - a.0) * slope, slope))
    }
}

impl Clip {
    /// Normalizes: length at least one step, notes inside the clip, at most the clip
    /// length long, pitch and velocity in MIDI range, sorted by start.
    pub fn new(len: u32, notes: &[Note]) -> Box<Clip> {
        let len = len.max(STEP_TICKS);
        let mut v: Vec<Note> = notes
            .iter()
            .filter(|n| n.start < len && n.vel > 0)
            .take(MAX_NOTES)
            .map(|n| Note::new(n.start, n.len.clamp(1, len), n.pitch.min(127), n.vel.min(127)))
            .collect();
        v.sort_by_key(|n| (n.start, n.pitch));
        Box::new(Clip { len, notes: v, audio: None, gain: 1.0, fit: false, region: Region::default(), slices: Slices::default(), stretch: None, follow_action: FollowAction::None, follow_after_ticks: 0 })
    }

    /// An audio clip `len` ticks long playing `sample`.
    pub fn audio(len: u32, sample: Arc<Sample>, gain: f32, fit: bool) -> Box<Clip> {
        Self::with_audio(len, AudioData::Resident(sample), gain, fit)
    }

    /// An audio clip `len` ticks long streaming `source` from disk.
    pub fn streamed(len: u32, source: Arc<StreamSource>, gain: f32, fit: bool) -> Box<Clip> {
        Self::with_audio(len, AudioData::Streamed(source), gain, fit)
    }

    fn with_audio(len: u32, audio: AudioData, gain: f32, fit: bool) -> Box<Clip> {
        let gain = if gain.is_finite() { gain.clamp(0.0, 4.0) } else { 1.0 };
        Box::new(Clip { len: len.max(STEP_TICKS), notes: Vec::new(), audio: Some(audio), gain, fit, region: Region::default(), slices: Slices::default(), stretch: None, follow_action: FollowAction::None, follow_after_ticks: 0 })
    }

    /// Sets where the clip plays in its file. Positions past the clip end are moved
    /// inside it; warp markers that are not finite or not ascending are dropped, and
    /// fewer than two leave the clip unwarped.
    pub fn with_region(mut self: Box<Clip>, mut region: Region) -> Box<Clip> {
        let last = self.len.saturating_sub(1);
        region.start = region.start.min(last);
        region.loop_start = region.loop_start.min(last);
        let mut warp: Vec<(f64, f64)> = Vec::with_capacity(region.warp.len());
        for &(t, sec) in &region.warp {
            if t.is_finite() && sec.is_finite() && warp.last().is_none_or(|p: &(f64, f64)| t > p.0) {
                warp.push((t, sec));
            }
        }
        if warp.len() < 2 {
            warp.clear();
        }
        region.warp = warp;
        self.region = region;
        if let Some(st) = &mut self.stretch {
            st.slope = uniform_slope(&self.region.warp);
        }
        self
    }

    /// Puts the clip in beats mode with `slices`, keeping those with finite values in
    /// ascending tick order and a file second of at least 0. Fewer than one leaves the
    /// clip as it was.
    pub fn with_slices(mut self: Box<Clip>, slices: Slices) -> Box<Clip> {
        let mut at: Vec<(f64, f64)> = Vec::with_capacity(slices.at.len());
        for &(t, sec) in &slices.at {
            if t.is_finite() && sec.is_finite() && sec >= 0.0 && at.last().is_none_or(|p: &(f64, f64)| t > p.0) {
                at.push((t, sec));
            }
        }
        self.slices = Slices { at, looping: slices.looping };
        self
    }

    /// Puts the clip in Complex mode, with the file's attacks in seconds (those that
    /// are finite and at least 0, sorted).
    pub fn with_stretch(mut self: Box<Clip>, attacks: &[f64]) -> Box<Clip> {
        let mut a: Vec<f64> = attacks.iter().copied().filter(|x| x.is_finite() && *x >= 0.0).collect();
        a.sort_by(f64::total_cmp);
        a.dedup();
        self.stretch = Some(Stretch { attacks: a, slope: uniform_slope(&self.region.warp) });
        self
    }

    /// True when the clip plays time-stretched at `tps` ticks per output frame and `sr`
    /// output frames per second: in Complex mode, with warp markers and no slices, and
    /// off the tempo by more than [`AT_TEMPO`].
    #[inline]
    pub fn stretched(&self, tps: f64, sr: f64) -> bool {
        let Some(st) = &self.stretch else { return false };
        let at_tempo = st.slope.is_some_and(|s| (s * tps * sr - 1.0).abs() < AT_TEMPO);
        !self.region.warp.is_empty() && self.slices.at.is_empty() && !at_tempo
    }

    /// The clip tick heard `t` ticks after a launch: `None` before the launch and after
    /// the end of a one-shot clip.
    #[inline]
    pub fn position(&self, t: f64) -> Option<f64> {
        self.position_lap(t).map(|p| p.0)
    }

    /// Like [`Clip::position`], with how many times the clip has gone back to its loop
    /// start by then.
    #[inline]
    pub fn position_lap(&self, t: f64) -> Option<(f64, u64)> {
        // Rounding can leave the first frame a hair before the launch.
        if t < -EPS {
            return None;
        }
        let len = self.len as f64;
        let x = self.region.start as f64 + t.max(0.0);
        // Rounding can leave the position a hair before the end: that is the wrap.
        if len - x >= EPS {
            return Some((x, 0));
        }
        if self.region.one_shot {
            return None;
        }
        let ls = self.region.loop_start as f64;
        let laps = ((x - len) / (len - ls)).floor();
        let x = ls + (x - len).rem_euclid(len - ls);
        Some(if len - x < EPS { (ls, laps as u64 + 2) } else { (x, laps as u64 + 1) })
    }

    /// True once a one-shot clip launched `t` ticks ago has played to its end.
    #[inline]
    fn ended(&self, t: f64) -> bool {
        self.region.one_shot && self.region.start as f64 + t >= self.len as f64 - EPS
    }

    /// File frame at clip tick `x`, and file frames per output frame there. `rate` is
    /// the frame rate of the data (the engine's for a resident sample, the file's for a
    /// streamed one), `native` the frames per output frame at the file's own speed.
    #[inline]
    pub(crate) fn frame_at(&self, x: f64, tps: f64, frames: f64, rate: f64, native: f64) -> (f64, f64) {
        if let Some((sec, slope)) = self.region.warp_at(x) {
            (sec * rate, slope * rate * tps)
        } else if self.fit {
            let d = frames * tps / self.len as f64;
            (x / tps * d, d)
        } else {
            (x / tps * native, native)
        }
    }

    /// The reads of the file that make clip tick `x`, into `out`; returns how many, and
    /// the earliest file frame the next reads may go back to. A file of `frames` frames
    /// at `rate` frames per second; `native` is its own speed in file frames per output
    /// frame, `tps` ticks per output frame.
    #[inline]
    pub fn reads(&self, x: f64, tps: f64, frames: f64, rate: f64, native: f64, out: &mut [Read; MAX_READS]) -> (usize, f64) {
        let s = &self.slices.at;
        let i = s.partition_point(|p| p.0 <= x);
        if i == 0 {
            let (pos, speed) = self.frame_at(x, tps, frames, rate, native);
            out[0] = Read { pos, speed, gain: 1.0 };
            return (1, pos);
        }
        let i = i - 1;
        let d = (x - s[i].0) / tps;
        let mut n = 0;
        // Crossfade from the previous slice only if playback came through this slice's
        // start: not when it was entered after it (a launch, a loop back).
        let entered = |e: u32| (s[i].0..=x).contains(&(e as f64));
        let through = !entered(self.region.start) && (self.region.one_shot || !entered(self.region.loop_start));
        if i > 0 && d < SLICE_FADE && through {
            let w = (d / SLICE_FADE) as f32;
            self.slice_reads(i, d, tps, rate, native, w, out, &mut n);
            self.slice_reads(i - 1, (x - s[i - 1].0) / tps, tps, rate, native, 1.0 - w, out, &mut n);
            (n, s[i - 1].1 * rate)
        } else {
            self.slice_reads(i, d, tps, rate, native, 1.0, out, &mut n);
            (n, s[i].1 * rate)
        }
    }

    /// The reads of slice `i`, `d` output frames after it started, weighted `g`.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn slice_reads(&self, i: usize, d: f64, tps: f64, rate: f64, native: f64, g: f32, out: &mut [Read; MAX_READS], n: &mut usize) {
        let s = &self.slices.at;
        let start = s[i].1 * rate;
        let f = d * native;
        let mut push = |p: f64, g: f32| {
            if *n < MAX_READS && g > 0.0 {
                out[*n] = Read { pos: start + p, speed: native, gain: g };
                *n += 1;
            }
        };
        // The audio the slice has before the next one starts, and the file frames its
        // time would take at the file's speed. When the audio lasts (the clip is at or
        // above its file's tempo) it plays straight on, into the audio that follows
        // while the next slice fades in; the last slice runs on.
        let mat = s.get(i + 1).map_or(f64::INFINITY, |b| (b.1 - s[i].1) * rate);
        let slot = s.get(i + 1).map_or(f64::INFINITY, |b| (b.0 - s[i].0) / tps * native);
        let fade = SLICE_FADE * native;
        // (Within a frame: rounding must not start a loop at the file's own tempo.)
        if f < mat - fade || mat + 1.0 >= slot {
            push(f, g);
            return;
        }
        let half = mat / 2.0;
        match self.slices.looping {
            SliceLoop::Forward if half > 2.0 * fade => {
                // The second half again and again, crossfading into its start before
                // each end.
                let p = if f < mat { f } else { half + (f - mat) % half };
                if p >= mat - fade {
                    let w = ((p - (mat - fade)) / fade) as f32;
                    push(p, g * (1.0 - w));
                    push(p - half, g * w);
                } else {
                    push(p, g);
                }
            }
            SliceLoop::BackAndForth if half > 2.0 * fade => {
                if f < mat {
                    push(f, g);
                } else {
                    let v = (f - mat) % (2.0 * half);
                    push(if v < half { mat - v } else { v }, g);
                }
            }
            // Off, or a slice too short to loop: fade out before its audio ends.
            _ => {
                if f < mat {
                    push(f, g * ((mat - f) / fade) as f32);
                }
            }
        }
    }
}

/// A clip placed on the arrangement. It plays the track's clip in `slot` (usually a pool
/// slot at or above [`MAX_SCENES`]) for `len` ticks from `start`, looping it if longer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArrClip {
    pub start: u32,
    pub len: u32,
    pub slot: u16,
}

pub enum Cmd {
    Play,
    Stop,
    SetBpm(f32),
    /// The master limiter: lookahead (ms, 1.5 to 6), release (ms), ceiling and input gain
    /// (dB). A new lookahead starts the limiter over.
    SetLimiter { lookahead_ms: f32, release_ms: f32, ceiling_db: f32, gain_db: f32, true_peak: bool },
    Locate(u32),
    SetLoop { on: bool, start: u32, end: u32 },
    Launch { track: u8, slot: u16 },
    StopTrack(u8),
    LaunchScene(u16),
    StopAll,
    SetQuantization(u32),
    SetNudge(f32),
    Panic,
    SetFreeze { on: bool, bars: f32 },
    SetFollowAction { track: u8, slot: u16, action: FollowAction, after_ticks: u32 },
    BackToArrangement,
    SetClip { track: u8, slot: u16, clip: Box<Clip> },
    DeleteClip { track: u8, slot: u16 },
    ArrClear(u8),
    ArrAdd { track: u8, clip: ArrClip },
    SetVolume(u8, f32),
    SetPan(u8, f32),
    SetMute(u8, bool),
    SetSolo(u8, bool),
    /// Post-fader send level (linear, 0..1) from a track to return `ret` (0-based).
    SetSend { track: u8, ret: u8, gain: f32 },
    SetReturnPreFader { ret: u8, pre: bool },
    /// Routes soloed tracks to outputs 3-4 (Solo-as-Cue) instead of muting other tracks on Main 1-2.
    SetCueOut(bool),
    /// MIDI channel 0..15 the track's clips play on.
    SetMidiChannel(u8, u8),
    SetInstrument(u8, Option<DeviceSlot>),
    InsertFx { track: u8, index: u8, dev: DeviceSlot },
    RemoveFx { track: u8, index: u8 },
    MoveFx { track: u8, from: u8, to: u8 },
    /// MIDI effects before the instrument of a track (not a return or the master).
    InsertMidiFx { track: u8, index: u8, dev: MidiSlot },
    RemoveMidiFx { track: u8, index: u8 },
    MoveMidiFx { track: u8, from: u8, to: u8 },
    /// `slot` -1 is the instrument, 0.. the effects, -2 - i the MIDI effect i.
    SetDeviceOn { track: u8, slot: i8, on: bool },
    SetParam { track: u8, slot: i8, param: u16, value: f32 },
    ResetTrack(u8),
    ResetAll,
}

/// Things the engine hands back to be freed off the audio thread.
pub enum Garbage {
    Device(DeviceSlot),
    Midi(MidiSlot),
    Clip(Box<Clip>),
}

/// What the engine reports back to the UI for one bus.
#[derive(Default)]
pub struct TrackShared {
    pub playing_slot: AtomicI32,
    /// -1 nothing queued, -2 stop queued, otherwise the slot queued to launch.
    pub queued: AtomicI32,
    /// Position inside the playing session clip in ticks, -1 when none.
    pub clip_tick: AtomicI32,
    pub follows_arr: AtomicBool,
    pub peak_l: AtomicU32,
    pub peak_r: AtomicU32,
}

#[derive(Default)]
pub struct Shared {
    pub playing: AtomicBool,
    /// Song position in ticks (f64 bits).
    pub song_pos: AtomicU64,
    pub load_last: AtomicU32,
    pub load_peak: AtomicU32,
    pub frames_last: AtomicU32,
    pub callbacks: AtomicU64,
    pub overruns: AtomicU64,
    pub nonfinite: AtomicU64,
    pub dropped_events: AtomicU64,
    /// Output frames of streamed clips that played silence because the disk had not
    /// delivered them yet.
    pub stream_misses: AtomicU64,
    /// Loudest sample of the master bus before its fader (f32 bits), since the last reset.
    pub master_in_peak: AtomicU32,
    /// Lowest gain of the master limiter (f32 bits), since the last reset; 1 when it did
    /// not act.
    pub limiter_min_gain: AtomicU32,
    /// Output frames the master limiter turned down by more than 0.1 dB.
    pub limited_frames: AtomicU64,
    /// Errors the audio device reported (on macOS, overloads of its I/O thread).
    pub device_errors: AtomicU64,
    /// Lowest master limiter gain (f32 bits) since the UI last read it.
    pub limiter_meter: AtomicU32,
    /// Output samples the limiter's last-resort instant cut acted on (should stay 0).
    pub limiter_safety: AtomicU64,
    /// The limiter's lookahead in frames (plus its true-peak detector's delay).
    pub limiter_latency: AtomicU32,
    /// How late the output is in all, in frames: the compensated track and return
    /// latency, the master's chain and the limiter.
    pub output_latency: AtomicU32,
    /// A delay compensation was cut to [`crate::pdc::PDC_MAX`].
    pub pdc_clamped: AtomicBool,
    /// Song position being heard (f64 bits): the song position less the output latency
    /// while playing.
    pub heard_pos: AtomicU64,
    pub tracks: [TrackShared; NUM_BUSES],
}

impl Shared {
    /// Starts the master peak and limiter readings over.
    pub fn reset_master_stats(&self) {
        self.limiter_meter.store(1f32.to_bits(), Relaxed);
        self.master_in_peak.store(0, Relaxed);
        self.limiter_min_gain.store(1f32.to_bits(), Relaxed);
        self.limited_frames.store(0, Relaxed);
    }

    /// Called by the host after each callback with the fraction of the buffer period it used.
    pub fn report_load(&self, load: f32, frames: u32) {
        self.load_last.store(load.to_bits(), Relaxed);
        self.load_peak.fetch_max(load.to_bits(), Relaxed);
        self.frames_last.store(frames, Relaxed);
        self.callbacks.fetch_add(1, Relaxed);
        if load > 1.0 {
            self.overruns.fetch_add(1, Relaxed);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Queued {
    Slot(u16),
    Stop,
}

const ORDER_ALL_OFF: u8 = 0;
const ORDER_OFF: u8 = 1;
const ORDER_ON: u8 = 2;

#[derive(Clone, Copy, Default)]
struct RawEv {
    offset: u32,
    order: u8,
    pitch: u8,
    vel: u8,
}

struct EvBuf {
    evs: Box<[RawEv; MAX_EVENTS]>,
    len: usize,
    dropped: u64,
}

impl EvBuf {
    fn push(&mut self, offset: u32, order: u8, pitch: u8, vel: u8) {
        if self.len < MAX_EVENTS {
            self.evs[self.len] = RawEv { offset, order, pitch, vel };
            self.len += 1;
        } else {
            self.dropped += 1;
        }
    }
}

struct Track {
    instrument: Option<DeviceSlot>,
    midi_fx: [Option<MidiSlot>; MAX_MIDI_FX],
    midi_count: usize,
    /// What the instrument hears, kept balanced.
    guard: Guard,
    fx: [Option<DeviceSlot>; MAX_FX],
    fx_count: usize,
    clips: [Option<Box<Clip>>; MAX_SLOTS],
    arr: [ArrClip; MAX_ARR],
    arr_len: usize,
    playing: Option<u16>,
    /// Session clock tick at which the playing clip started.
    origin: f64,
    queued: Option<Queued>,
    follows_arr: bool,
    clip_tick: i32,
    channel: u8,
    /// Notes currently held on the instrument (bitset over 128 pitches).
    held: [u64; 2],
    /// Release every held note at the start of the next run.
    pending_off: bool,
    volume: f32,
    pan: f32,
    mute: bool,
    solo: bool,
    gain_cur: f32,
    pan_cur: f32,
    /// Send levels to each return, and their smoothed values.
    sends: [f32; MAX_RETURNS],
    send_cur: [f32; MAX_RETURNS],
    /// Source bound to each of the track's stream windows, and the run that last used it.
    win_src: [u64; WINDOWS_PER_TRACK],
    win_used: [u64; WINDOWS_PER_TRACK],
    /// Continuous file-frame cursor for unwarped (non-fit, non-sliced) audio clips so
    /// live BPM changes never jump inside the sample.
    unwarped: UnwarpedCursor,
}

#[derive(Clone, Copy, Debug)]
struct UnwarpedCursor {
    key: (u16, usize),
    lap: u64,
    next_t: f64,
    pos: f64,
}

impl Default for UnwarpedCursor {
    fn default() -> Self {
        Self { key: (u16::MAX, 0), lap: 0, next_t: 0.0, pos: 0.0 }
    }
}

impl UnwarpedCursor {
    #[inline]
    fn reset(&mut self) {
        self.key = (u16::MAX, 0);
    }

    #[inline]
    fn next(&mut self, key: (u16, usize), local: f64, lap: u64, tps: f64, native: f64) -> f64 {
        if key != self.key || lap != self.lap || (local - self.next_t).abs() > 1e-3 {
            self.key = key;
            self.lap = lap;
            self.pos = local / tps * native;
        }
        let pos = self.pos;
        self.pos += native;
        self.next_t = local + tps;
        pos
    }
}

impl Track {
    fn new() -> Self {
        Track {
            instrument: None,
            midi_fx: Default::default(),
            midi_count: 0,
            guard: Guard::default(),
            fx: Default::default(),
            fx_count: 0,
            clips: std::array::from_fn(|_| None),
            arr: [ArrClip::default(); MAX_ARR],
            arr_len: 0,
            playing: None,
            origin: 0.0,
            queued: None,
            follows_arr: true,
            clip_tick: -1,
            channel: 0,
            held: [0; 2],
            pending_off: false,
            volume: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            gain_cur: 1.0,
            pan_cur: 0.0,
            sends: [0.0; MAX_RETURNS],
            send_cur: [0.0; MAX_RETURNS],
            win_src: [0; WINDOWS_PER_TRACK],
            win_used: [0; WINDOWS_PER_TRACK],
            unwarped: UnwarpedCursor::default(),
        }
    }

    /// The MIDI effect at `slot` -2 - i.
    fn midi_mut(&mut self, slot: i8) -> Option<&mut MidiSlot> {
        let i = (-(slot as i32) - 2) as usize;
        if slot <= -2 && i < self.midi_count { self.midi_fx[i].as_mut() } else { None }
    }

    /// Latency of the instrument and audio effects, switched-on ones only.
    fn chain_latency(&self) -> u32 {
        self.instrument.as_ref().map_or(0, |d| d.latency()) + self.fx[..self.fx_count].iter().flatten().map(|d| d.latency()).sum::<u32>()
    }

    fn device_mut(&mut self, slot: i8) -> Option<&mut DeviceSlot> {
        if slot == -1 {
            self.instrument.as_mut()
        } else if slot < 0 {
            None
        } else if (slot as usize) < self.fx_count {
            self.fx[slot as usize].as_mut()
        } else {
            None
        }
    }
}

/// UI-side handle: sends commands, frees what the engine hands back, reads state.
pub struct Controller {
    tx: Producer<Cmd>,
    garbage: Consumer<Garbage>,
    pub shared: Arc<Shared>,
    pub streamer: Arc<Streamer>,
    pub sr: f32,
}

impl Controller {
    /// Queues a command. Returns false if the queue is full (the command, and any
    /// device or clip in it, is dropped here on the calling thread).
    pub fn send(&mut self, cmd: Cmd) -> bool {
        self.collect();
        self.tx.push(cmd).is_ok()
    }

    /// Frees devices and clips the engine has handed back.
    pub fn collect(&mut self) {
        while let Ok(g) = self.garbage.pop() {
            drop(g);
        }
    }

    pub fn device(&self, kind: DeviceKind) -> DeviceSlot {
        DeviceSlot::new(kind, self.sr)
    }

    /// Song position in ticks.
    pub fn song_pos(&self) -> f64 {
        f64::from_bits(self.shared.song_pos.load(Relaxed))
    }
}

/// Audio-thread side. Everything it needs is allocated in [`create`].
pub struct Engine {
    sr: f32,
    rx: Consumer<Cmd>,
    garbage: Producer<Garbage>,
    shared: Arc<Shared>,
    streamer: Arc<Streamer>,
    run_id: u64,
    tracks: Vec<Track>,
    bpm: f32,
    playing: bool,
    clock: f64,
    song: f64,
    next_bar: f64,
    /// Global launch quantization in ticks (`0` = immediate / None, default `BAR_TICKS`).
    quant_ticks: u32,
    /// Momentary CDJ-style tempo nudge factor (-0.10..=0.10, e.g. ±0.03 for ±3%).
    nudge: f32,
    /// Fixed stereo ring buffer on the master for Live Freeze / Capture Looping.
    freeze: FreezeBuffer,
    /// Per-return pre-fader send routing (false = post-fader, default).
    return_pre_fader: [bool; MAX_RETURNS],
    cue_out: bool,
    cue_l: Vec<f32>,
    cue_r: Vec<f32>,
    pre_l: Vec<f32>,
    pre_r: Vec<f32>,
    force_launch: bool,
    loop_on: bool,
    loop_start: f64,
    loop_end: f64,
    smooth_k: f32,
    limiter: crate::limiter::MasterLimiter,
    frames_rendered: u64,
    evs: EvBuf,
    midi: Box<[MidiEvent; MAX_EVENTS * 2]>,
    /// Scratch lists of the MIDI effect chain (see [`run_chain`]).
    midi_bufs: [MidiBuf; 3],
    buf_l: Box<[f32; BLOCK]>,
    buf_r: Box<[f32; BLOCK]>,
    mix_l: Box<[f32; BLOCK]>,
    mix_r: Box<[f32; BLOCK]>,
    out_l: Box<[f32; BLOCK]>,
    out_r: Box<[f32; BLOCK]>,
    /// Inputs of the return tracks, summed from the tracks' sends.
    ret_l: Box<[[f32; BLOCK]; MAX_RETURNS]>,
    ret_r: Box<[[f32; BLOCK]; MAX_RETURNS]>,
    /// Time-stretch state of each track.
    stretch: Box<[Stretcher]>,
    /// Delay compensation lines: tracks, then returns.
    pdc: Box<[crate::pdc::DelayLine]>,
    pdc_pre: Box<[crate::pdc::DelayLine]>,
    pdc_ret_in: Box<[crate::pdc::DelayLine]>,
    dly_l: Box<[f32; BLOCK]>,
    dly_r: Box<[f32; BLOCK]>,
    /// Compensation of the last run, and the master chain's latency.
    plan: crate::pdc::Plan,
    master_latency: u32,
    /// Where the song last jumped (play, locate, stop), and whether it has looped since:
    /// the heard position does not go back past a jump, and wraps after a loop.
    jump_pos: f64,
    looped: bool,
}

pub fn create(sr: f32) -> (Engine, Controller) {
    crate::interp::prepare();
    let mut planner = realfft::RealFftPlanner::<f32>::new();
    let (tx, rx) = RingBuffer::new(CMD_CAPACITY);
    let (gtx, grx) = RingBuffer::new(GARBAGE_CAPACITY);
    let shared = Arc::new(Shared::default());
    shared.reset_master_stats();
    for t in &shared.tracks {
        t.playing_slot.store(-1, Relaxed);
        t.queued.store(-1, Relaxed);
        t.clip_tick.store(-1, Relaxed);
        t.follows_arr.store(true, Relaxed);
    }
    let streamer = Streamer::new(MAX_TRACKS * WINDOWS_PER_TRACK, WINDOW_FRAMES);
    let limiter = crate::limiter::MasterLimiter::new(sr);
    shared.limiter_latency.store(limiter.latency_frames() as u32, Relaxed);
    let engine = Engine {
        sr,
        rx,
        garbage: gtx,
        shared: shared.clone(),
        streamer: streamer.clone(),
        run_id: 0,
        tracks: (0..NUM_BUSES).map(|_| Track::new()).collect(),
        bpm: 120.0,
        playing: false,
        clock: 0.0,
        song: 0.0,
        next_bar: BAR_TICKS as f64,
        quant_ticks: BAR_TICKS,
        nudge: 0.0,
        freeze: FreezeBuffer::new(sr),
        return_pre_fader: [false; MAX_RETURNS],
        cue_out: false,
        cue_l: vec![0.0; BLOCK],
        cue_r: vec![0.0; BLOCK],
        pre_l: vec![0.0; BLOCK],
        pre_r: vec![0.0; BLOCK],
        force_launch: false,
        loop_on: false,
        loop_start: 0.0,
        loop_end: 0.0,
        smooth_k: tau_coef(0.005, sr),
        limiter,
        frames_rendered: 0,
        evs: EvBuf { evs: Box::new([RawEv::default(); MAX_EVENTS]), len: 0, dropped: 0 },
        midi: Box::new([MidiEvent::default(); MAX_EVENTS * 2]),
        midi_bufs: [MidiBuf::new(), MidiBuf::new(), MidiBuf::new()],
        buf_l: Box::new([0.0; BLOCK]),
        buf_r: Box::new([0.0; BLOCK]),
        mix_l: Box::new([0.0; BLOCK]),
        mix_r: Box::new([0.0; BLOCK]),
        out_l: Box::new([0.0; BLOCK]),
        out_r: Box::new([0.0; BLOCK]),
        ret_l: Box::new([[0.0; BLOCK]; MAX_RETURNS]),
        ret_r: Box::new([[0.0; BLOCK]; MAX_RETURNS]),
        stretch: (0..MAX_TRACKS).map(|_| Stretcher::new(crate::stretch::N, &mut planner)).collect(),
        pdc: (0..MAX_TRACKS + MAX_RETURNS).map(|_| crate::pdc::DelayLine::new()).collect(),
        pdc_pre: (0..MAX_TRACKS).map(|_| crate::pdc::DelayLine::new()).collect(),
        pdc_ret_in: (0..MAX_RETURNS).map(|_| crate::pdc::DelayLine::new()).collect(),
        dly_l: Box::new([0.0; BLOCK]),
        dly_r: Box::new([0.0; BLOCK]),
        plan: crate::pdc::Plan::default(),
        master_latency: 0,
        jump_pos: 0.0,
        looped: false,
    };
    (engine, Controller { tx, garbage: grx, shared, streamer, sr })
}

/// Sample offset inside a run of `n` samples for a position `ticks` after the run start.
#[inline]
fn offset(ticks: f64, tps: f64, n: usize) -> u32 {
    ((ticks / tps + EPS).floor().max(0.0) as usize).min(n - 1) as u32
}

/// Adds note-ons and note-offs of `clip` for the clip-local range starting at `local0`
/// and `span` ticks long (wrapping at the clip end), `base` ticks after the run start.
fn gather(clip: &Clip, local0: f64, span: f64, mut base: f64, tps: f64, n: usize, out: &mut EvBuf) {
    let len = clip.len as f64;
    let mut a = local0.rem_euclid(len);
    let mut remaining = span;
    while remaining > EPS {
        let seg = remaining.min(len - a);
        let b = a + seg;
        for note in &clip.notes {
            let s = note.start as f64;
            if s >= a && s < b {
                out.push(offset(base + s - a, tps, n), ORDER_ON, note.pitch, note.vel);
            }
            let mut e = (note.start + note.len) as f64;
            if e >= len {
                e -= len;
            }
            if e >= a && e < b {
                out.push(offset(base + e - a, tps, n), ORDER_OFF, note.pitch, 0);
            }
        }
        remaining -= seg;
        base += seg;
        a = 0.0;
    }
}

#[inline]
fn held_get(h: &[u64; 2], p: u8) -> bool {
    h[(p >> 6) as usize] & (1 << (p & 63)) != 0
}

#[inline]
fn held_set(h: &mut [u64; 2], p: u8, on: bool) {
    let bit = 1u64 << (p & 63);
    if on {
        h[(p >> 6) as usize] |= bit;
    } else {
        h[(p >> 6) as usize] &= !bit;
    }
}

/// Sorts the raw events and turns them into MIDI, tracking held notes so that every
/// note-off matches a sounding note and "all off" releases exactly what is held.
fn finalize(evs: &mut EvBuf, held: &mut [u64; 2], channel: u8, out: &mut [MidiEvent]) -> usize {
    let raw = &mut evs.evs[..evs.len];
    // Insertion sort: runs are short and usually already ordered.
    for i in 1..raw.len() {
        let mut j = i;
        while j > 0 && (raw[j - 1].offset, raw[j - 1].order) > (raw[j].offset, raw[j].order) {
            raw.swap(j - 1, j);
            j -= 1;
        }
    }
    let on = 0x90 | (channel & 0x0F);
    let off = 0x80 | (channel & 0x0F);
    let mut n = 0;
    let mut emit = |e: MidiEvent, n: &mut usize| {
        if *n < out.len() {
            out[*n] = e;
            *n += 1;
        }
    };
    for r in raw.iter() {
        match r.order {
            ORDER_ALL_OFF => {
                for p in 0..128u8 {
                    if held_get(held, p) {
                        emit(MidiEvent { offset: r.offset, status: off, d1: p, d2: 64 }, &mut n);
                    }
                }
                *held = [0; 2];
                emit(crate::midi::marker(channel, r.offset), &mut n);
            }
            ORDER_OFF => {
                if held_get(held, r.pitch) {
                    emit(MidiEvent { offset: r.offset, status: off, d1: r.pitch, d2: 64 }, &mut n);
                    held_set(held, r.pitch, false);
                }
            }
            _ => {
                if held_get(held, r.pitch) {
                    emit(MidiEvent { offset: r.offset, status: off, d1: r.pitch, d2: 64 }, &mut n);
                }
                emit(MidiEvent { offset: r.offset, status: on, d1: r.pitch, d2: r.vel.max(1) }, &mut n);
                held_set(held, r.pitch, true);
            }
        }
    }
    evs.len = 0;
    n
}

impl Engine {
    pub fn sample_rate(&self) -> f32 {
        self.sr
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Frames rendered since the engine was made.
    pub fn frames_rendered(&self) -> u64 {
        self.frames_rendered
    }

    /// How late the output is, in frames: the delay compensation (largest track latency
    /// plus largest return latency), the master chain's latency, and the limiter's
    /// lookahead (plus its true-peak detector's delay in True Peak mode).
    pub fn latency_frames(&self) -> usize {
        (self.plan.tracks + self.plan.returns + self.master_latency) as usize + self.limiter.latency_frames()
    }

    /// The delay compensation in use (from the last run).
    pub fn pdc_plan(&self) -> crate::pdc::Plan {
        self.plan
    }

    /// The song position being heard: see [`Shared::heard_pos`].
    pub fn heard_pos(&self) -> f64 {
        if !self.playing {
            return self.song;
        }
        let mut h = self.song - self.latency_frames() as f64 * self.tps();
        if self.looped && self.loop_on && h < self.loop_start {
            h += self.loop_end - self.loop_start;
        }
        if !self.looped { h.max(self.jump_pos) } else { h }
    }

    /// Ticks per sample at the current tempo.
    fn tps(&self) -> f64 {
        (self.bpm as f64 * (1.0 + self.nudge as f64)) / 60.0 * PPQ as f64 / self.sr as f64
    }

    /// Renders interleaved audio. Realtime-safe: no allocation, no frees, no locks.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        self.drain();
        let frames = out.len() / channels;
        self.frames_rendered += frames as u64;
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(BLOCK);
            self.render(n);
            for i in 0..n {
                let o = (done + i) * channels;
                out[o] = self.out_l[i];
                if channels > 1 {
                    out[o + 1] = self.out_r[i];
                }
                if channels >= 4 {
                    out[o + 2] = self.cue_l[i];
                    out[o + 3] = self.cue_r[i];
                    for c in 4..channels {
                        out[o + c] = 0.0;
                    }
                } else {
                    for c in 2..channels {
                        out[o + c] = 0.0;
                    }
                }
            }
            done += n;
        }
        self.publish();
    }

    fn drain(&mut self) {
        while let Ok(cmd) = self.rx.pop() {
            self.apply(cmd);
        }
    }

    fn discard(&mut self, g: Garbage) {
        if let Err(rtrb::PushError::Full(g)) = self.garbage.push(g) {
            // Never free on the audio thread: leak instead. Only happens if the UI
            // stops collecting while more than GARBAGE_CAPACITY items pile up.
            std::mem::forget(g);
        }
    }

    fn reset_track(&mut self, t: usize) {
        let old = std::mem::replace(&mut self.tracks[t], Track::new());
        if let Some(st) = self.stretch.get_mut(t) {
            st.stop();
        }
        // Keep the note-off duty: whatever the old instrument held is released by
        // dropping it; a fresh track has nothing held.
        let Track { instrument, fx, clips, midi_fx, .. } = old;
        if let Some(d) = instrument {
            self.discard(Garbage::Device(d));
        }
        for d in midi_fx.into_iter().flatten() {
            self.discard(Garbage::Midi(d));
        }
        for d in fx.into_iter().flatten() {
            self.discard(Garbage::Device(d));
        }
        for c in clips.into_iter().flatten() {
            self.discard(Garbage::Clip(c));
        }
    }

    fn launch(&mut self, t: usize, slot: u16) {
        let tr = &mut self.tracks[t];
        tr.queued = if tr.clips.get(slot as usize).is_some_and(|c| c.is_some()) {
            Some(Queued::Slot(slot))
        } else {
            Some(Queued::Stop)
        };
    }

    fn recompute_next_bar(&mut self) {
        if self.quant_ticks == 0 {
            self.next_bar = self.clock;
        } else {
            let q = self.quant_ticks as f64;
            self.next_bar = ((self.clock / q).floor() + 1.0) * q;
        }
    }

    fn play(&mut self) {
        if !self.playing {
            self.playing = true;
            self.jump_pos = self.song;
            self.looped = false;
            self.clock = self.song;
            self.recompute_next_bar();
            self.force_launch = true;
        }
    }

    /// Applies queued launches and stops at session clock tick `at`.
    fn apply_queued(&mut self, at: f64) {
        for tr in self.tracks[..MAX_TRACKS].iter_mut() {
            match tr.queued.take() {
                Some(Queued::Slot(s)) if tr.clips[s as usize].is_some() => {
                    tr.pending_off = true;
                    tr.playing = Some(s);
                    tr.origin = at;
                    tr.follows_arr = false;
                }
                Some(_) => {
                    tr.pending_off |= tr.playing.is_some();
                    tr.playing = None;
                }
                None => {}
            }
        }
    }

    fn apply(&mut self, cmd: Cmd) {
        let track_ok = |t: u8| (t as usize) < MAX_TRACKS;
        let bus_ok = |t: u8| (t as usize) < NUM_BUSES;
        let slot_ok = |s: u16| (s as usize) < MAX_SCENES;
        let any_slot_ok = |s: u16| (s as usize) < MAX_SLOTS;
        match cmd {
            Cmd::Play => self.play(),
            Cmd::Stop => {
                if self.playing {
                    self.playing = false;
                    for tr in &mut self.tracks {
                        tr.playing = None;
                        tr.queued = None;
                        tr.clip_tick = -1;
                        tr.pending_off = true;
                    }
                } else {
                    self.song = 0.0;
                }
                self.jump_pos = self.song;
                self.looped = false;
            }
            Cmd::SetBpm(b) => self.bpm = if b.is_finite() { b.clamp(20.0, 400.0) } else { 120.0 },
            Cmd::SetNudge(n) => self.nudge = if n.is_finite() { n.clamp(-0.10, 0.10) } else { 0.0 },
            Cmd::Panic => {
                for tr in &mut self.tracks {
                    tr.pending_off = true;
                    tr.queued = None;
                }
            }
            Cmd::SetFreeze { on, bars } => self.freeze.set(on, bars, self.bpm, self.sr),
            Cmd::SetFollowAction { track, slot, action, after_ticks } if track_ok(track) && slot_ok(slot) => {
                if let Some(c) = &mut self.tracks[track as usize].clips[slot as usize] {
                    c.follow_action = action;
                    c.follow_after_ticks = after_ticks;
                }
            }
            Cmd::SetLimiter { lookahead_ms, release_ms, ceiling_db, gain_db, true_peak } => {
                let frames = (lookahead_ms / 1000.0 * self.sr).round() as usize;
                if frames != self.limiter.lookahead_frames() {
                    self.limiter.set_lookahead(lookahead_ms);
                }
                self.limiter.set_release(release_ms);
                self.limiter.set_ceiling(ceiling_db);
                self.limiter.set_gain(gain_db);
                self.limiter.set_true_peak(true_peak);
                self.shared.limiter_latency.store(self.limiter.latency_frames() as u32, Relaxed);
            }
            Cmd::Locate(t) => {
                self.song = t as f64;
                self.jump_pos = self.song;
                self.looped = false;
                if self.playing {
                    for tr in &mut self.tracks {
                        tr.pending_off |= tr.follows_arr;
                    }
                }
            }
            Cmd::SetLoop { on, start, end } => {
                self.loop_on = on;
                self.loop_start = start as f64;
                self.loop_end = end as f64;
            }
            Cmd::SetQuantization(ticks) => {
                self.quant_ticks = if ticks == 0 { 0 } else { ticks.clamp(STEP_TICKS, BAR_TICKS * 16) };
                if self.playing {
                    self.recompute_next_bar();
                }
            }
            Cmd::Launch { track, slot } if track_ok(track) && slot_ok(slot) => {
                self.launch(track as usize, slot);
                if self.playing && self.quant_ticks == 0 {
                    self.force_launch = true;
                }
                self.play();
            }
            Cmd::StopTrack(t) if track_ok(t) => {
                let playing = self.playing;
                let immediate = self.quant_ticks == 0;
                let tr = &mut self.tracks[t as usize];
                if playing {
                    tr.queued = Some(Queued::Stop);
                    if immediate {
                        self.force_launch = true;
                    }
                } else {
                    tr.playing = None;
                    tr.queued = None;
                }
            }
            Cmd::LaunchScene(s) if slot_ok(s) => {
                for t in 0..MAX_TRACKS {
                    self.launch(t, s);
                }
                if self.playing && self.quant_ticks == 0 {
                    self.force_launch = true;
                }
                self.play();
            }
            Cmd::StopAll => {
                let immediate = self.quant_ticks == 0;
                for tr in self.tracks[..MAX_TRACKS].iter_mut() {
                    if tr.playing.is_some() {
                        tr.queued = Some(Queued::Stop);
                    }
                }
                if self.playing && immediate {
                    self.force_launch = true;
                }
            }
            Cmd::BackToArrangement => {
                for tr in &mut self.tracks {
                    tr.pending_off |= tr.playing.is_some();
                    tr.playing = None;
                    tr.queued = None;
                    tr.follows_arr = true;
                }
            }
            Cmd::SetClip { track, slot, clip } => {
                if track_ok(track) && any_slot_ok(slot) {
                    let old = self.tracks[track as usize].clips[slot as usize].replace(clip);
                    if let Some(c) = old {
                        self.discard(Garbage::Clip(c));
                    }
                } else {
                    self.discard(Garbage::Clip(clip));
                }
            }
            Cmd::DeleteClip { track, slot } if track_ok(track) && any_slot_ok(slot) => {
                let tr = &mut self.tracks[track as usize];
                let old = tr.clips[slot as usize].take();
                if tr.playing == Some(slot) {
                    tr.playing = None;
                    tr.pending_off = true;
                }
                if tr.queued == Some(Queued::Slot(slot)) {
                    tr.queued = None;
                }
                if let Some(c) = old {
                    self.discard(Garbage::Clip(c));
                }
            }
            Cmd::ArrClear(t) if track_ok(t) => {
                let tr = &mut self.tracks[t as usize];
                tr.arr_len = 0;
                tr.pending_off |= tr.follows_arr;
            }
            Cmd::ArrAdd { track, clip } if track_ok(track) => {
                let tr = &mut self.tracks[track as usize];
                if tr.arr_len < MAX_ARR && clip.len > 0 && any_slot_ok(clip.slot) {
                    tr.arr[tr.arr_len] = clip;
                    tr.arr_len += 1;
                }
            }
            Cmd::SetVolume(t, v) if bus_ok(t) => {
                self.tracks[t as usize].volume = if v.is_finite() { v.clamp(0.0, 4.0) } else { 0.0 }
            }
            Cmd::SetPan(t, p) if bus_ok(t) => {
                self.tracks[t as usize].pan = if p.is_finite() { p.clamp(-1.0, 1.0) } else { 0.0 }
            }
            Cmd::SetMute(t, m) if bus_ok(t) => self.tracks[t as usize].mute = m,
            Cmd::SetSolo(t, s) if track_ok(t) => self.tracks[t as usize].solo = s,
            Cmd::SetSend { track, ret, gain }
                if (ret as usize) < MAX_RETURNS
                    && (track_ok(track)
                        || ((track as usize) >= RETURN0
                            && (track as usize) < RETURN0 + MAX_RETURNS
                            && (ret as usize) > (track as usize - RETURN0))) =>
            {
                self.tracks[track as usize].sends[ret as usize] = if gain.is_finite() { gain.clamp(0.0, 1.0) } else { 0.0 }
            }
            Cmd::SetReturnPreFader { ret, pre } if (ret as usize) < MAX_RETURNS => {
                self.return_pre_fader[ret as usize] = pre;
            }
            Cmd::SetCueOut(on) => {
                self.cue_out = on;
            }
            Cmd::SetMidiChannel(t, ch) if track_ok(t) => {
                let tr = &mut self.tracks[t as usize];
                if tr.channel != ch & 0x0F {
                    tr.pending_off = true;
                    tr.channel = ch & 0x0F;
                }
            }
            Cmd::SetInstrument(t, dev) => {
                if track_ok(t) && dev.as_ref().is_none_or(|d| d.is_instrument) {
                    let tr = &mut self.tracks[t as usize];
                    let old = std::mem::replace(&mut tr.instrument, dev);
                    tr.held = [0; 2];
                    tr.guard = Guard::default();
                    tr.pending_off = true;
                    if let Some(d) = old {
                        self.discard(Garbage::Device(d));
                    }
                } else if let Some(d) = dev {
                    self.discard(Garbage::Device(d));
                }
            }
            Cmd::InsertFx { track, index, dev } => {
                if bus_ok(track) && !dev.is_instrument && self.tracks[track as usize].fx_count < MAX_FX {
                    let tr = &mut self.tracks[track as usize];
                    let at = (index as usize).min(tr.fx_count);
                    for i in (at..tr.fx_count).rev() {
                        tr.fx[i + 1] = tr.fx[i].take();
                    }
                    tr.fx[at] = Some(dev);
                    tr.fx_count += 1;
                } else {
                    self.discard(Garbage::Device(dev));
                }
            }
            Cmd::RemoveFx { track, index } if bus_ok(track) => {
                let tr = &mut self.tracks[track as usize];
                let i = index as usize;
                if i < tr.fx_count {
                    let d = tr.fx[i].take();
                    for k in i..tr.fx_count - 1 {
                        tr.fx[k] = tr.fx[k + 1].take();
                    }
                    tr.fx_count -= 1;
                    if let Some(d) = d {
                        self.discard(Garbage::Device(d));
                    }
                }
            }
            Cmd::MoveFx { track, from, to } if bus_ok(track) => {
                let tr = &mut self.tracks[track as usize];
                let (f, t) = (from as usize, to as usize);
                if f < tr.fx_count && t < tr.fx_count && f != t {
                    if f < t {
                        tr.fx[f..=t].rotate_left(1);
                    } else {
                        tr.fx[t..=f].rotate_right(1);
                    }
                }
            }
            Cmd::InsertMidiFx { track, index, dev } => {
                if track_ok(track) && self.tracks[track as usize].midi_count < MAX_MIDI_FX {
                    let tr = &mut self.tracks[track as usize];
                    let at = (index as usize).min(tr.midi_count);
                    for i in (at..tr.midi_count).rev() {
                        tr.midi_fx[i + 1] = tr.midi_fx[i].take();
                    }
                    tr.midi_fx[at] = Some(dev);
                    tr.midi_count += 1;
                    tr.pending_off = true;
                } else {
                    self.discard(Garbage::Midi(dev));
                }
            }
            Cmd::RemoveMidiFx { track, index } if track_ok(track) => {
                let tr = &mut self.tracks[track as usize];
                let i = index as usize;
                if i < tr.midi_count {
                    let d = tr.midi_fx[i].take();
                    for k in i..tr.midi_count - 1 {
                        tr.midi_fx[k] = tr.midi_fx[k + 1].take();
                    }
                    tr.midi_count -= 1;
                    tr.pending_off = true;
                    if let Some(d) = d {
                        self.discard(Garbage::Midi(d));
                    }
                }
            }
            Cmd::MoveMidiFx { track, from, to } if track_ok(track) => {
                let tr = &mut self.tracks[track as usize];
                let (f, t) = (from as usize, to as usize);
                if f < tr.midi_count && t < tr.midi_count && f != t {
                    if f < t {
                        tr.midi_fx[f..=t].rotate_left(1);
                    } else {
                        tr.midi_fx[t..=f].rotate_right(1);
                    }
                    tr.pending_off = true;
                }
            }
            Cmd::SetDeviceOn { track, slot, on } if bus_ok(track) => {
                let tr = &mut self.tracks[track as usize];
                if let Some(d) = tr.midi_mut(slot) {
                    if d.on != on {
                        d.on = on;
                        d.dev.reset();
                        tr.pending_off = true;
                    }
                } else if let Some(d) = tr.device_mut(slot) {
                    d.on = on;
                }
            }
            Cmd::SetParam { track, slot, param, value } if bus_ok(track) => {
                let tr = &mut self.tracks[track as usize];
                if let Some(d) = tr.midi_mut(slot) {
                    d.set_param(param as usize, value);
                } else if let Some(d) = tr.device_mut(slot) {
                    d.set_param(param as usize, value);
                }
            }
            Cmd::ResetTrack(t) if bus_ok(t) => self.reset_track(t as usize),
            Cmd::ResetAll => {
                self.playing = false;
                self.song = 0.0;
                self.clock = 0.0;
                self.loop_on = false;
                for t in 0..NUM_BUSES {
                    self.reset_track(t);
                }
            }
            // Out-of-range indices are ignored. Commands that carry a device or a clip
            // (SetInstrument, InsertFx, SetClip) are matched without guards above, so
            // nothing that owns heap memory reaches this arm and is dropped here.
            _ => {}
        }
    }

    fn render(&mut self, n: usize) {
        let mut pos = 0;
        while pos < n {
            if self.playing {
                if self.force_launch {
                    self.force_launch = false;
                    self.apply_queued(self.clock);
                }
                if self.quant_ticks > 0 && self.clock >= self.next_bar - EPS {
                    let at = self.next_bar;
                    self.apply_queued(at);
                    self.next_bar += self.quant_ticks as f64;
                }
            }
            let mut run = n - pos;
            let tps = self.tps();
            let looping = self.loop_on && self.loop_end > self.loop_start;
            if self.playing {
                if self.quant_ticks > 0 {
                    let to_bar = ((self.next_bar - self.clock) / tps - EPS).ceil().max(1.0) as usize;
                    run = run.min(to_bar);
                }
                if looping && self.song < self.loop_end - EPS {
                    let to_loop = ((self.loop_end - self.song) / tps - EPS).ceil().max(1.0) as usize;
                    run = run.min(to_loop);
                }
            }
            self.render_run(pos, run);
            if self.playing {
                let adv = run as f64 * tps;
                let before = self.song;
                self.clock += adv;
                self.song += adv;
                if looping && before < self.loop_end - EPS && self.song >= self.loop_end - EPS {
                    self.song = self.loop_start + (self.song - self.loop_end).max(0.0);
                    self.looped = true;
                    for tr in &mut self.tracks {
                        tr.pending_off |= tr.follows_arr;
                    }
                }
            }
            pos += run;
        }
    }

    fn render_run(&mut self, off: usize, n: usize) {
        let tps_now = self.tps();
        let tps = if self.playing { tps_now } else { 0.0 };
        let span = n as f64 * tps;
        let (clock, song) = (self.clock, self.song);
        let ctx = ProcessCtx {
            sr: self.sr,
            bpm: self.bpm,
            playing: self.playing,
            ppq: song / PPQ as f64,
            bar_ppq: (song / BAR_TICKS as f64).floor() * 4.0,
            sample_pos: song / tps_now,
            loop_on: self.loop_on,
            loop_start_ppq: self.loop_start / PPQ as f64,
            loop_end_ppq: self.loop_end / PPQ as f64,
        };
        self.run_id += 1;
        let run_id = self.run_id;
        let sr = self.sr as f64;
        let mut lt = [0u32; MAX_TRACKS];
        let mut lr = [0u32; MAX_RETURNS];
        let mut ret_edges = [[false; MAX_RETURNS]; MAX_RETURNS];
        for (t, l) in lt.iter_mut().enumerate() {
            *l = self.tracks[t].chain_latency();
        }
        for (j, l) in lr.iter_mut().enumerate() {
            let tr = &self.tracks[RETURN0 + j];
            *l = tr.chain_latency();
            for dest in (j + 1)..MAX_RETURNS {
                if tr.sends[dest] > 0.0 || tr.send_cur[dest] > 0.0 {
                    ret_edges[j][dest] = true;
                }
            }
        }
        self.plan = crate::pdc::Plan::new_with_chains(&lt, &lr, &ret_edges);
        self.master_latency = self.tracks[MASTER].chain_latency();
        let plan = self.plan;
        let Engine {
            tracks, buf_l, buf_r, mix_l, mix_r, out_l, out_r, cue_out, cue_l, cue_r, ret_l, ret_r, shared, smooth_k, limiter, freeze, return_pre_fader, pre_l, pre_r, evs, midi, midi_bufs, streamer, stretch, pdc, pdc_pre, pdc_ret_in, dly_l,
            dly_r, ..
        } = self;
        let windows = streamer.windows();
        let mut misses = 0u64;
        let k = *smooth_k;
        let any_solo = tracks[..MAX_TRACKS].iter().any(|t| t.solo);
        mix_l[..n].fill(0.0);
        mix_r[..n].fill(0.0);
        cue_l[..n].fill(0.0);
        cue_r[..n].fill(0.0);
        mix_r[..n].fill(0.0);
        for j in 0..MAX_RETURNS {
            ret_l[j][..n].fill(0.0);
            ret_r[j][..n].fill(0.0);
        }
        let mut nonfinite = 0u64;

        for (t, tr) in tracks[..MAX_TRACKS].iter_mut().enumerate() {
            if tr.pending_off {
                evs.push(0, ORDER_ALL_OFF, 0, 0);
                tr.pending_off = false;
            }
            tr.clip_tick = -1;
            let l = &mut buf_l[..n];
            let r = &mut buf_r[..n];
            l.fill(0.0);
            r.fill(0.0);
            // Audio clips are summed into the scratch buffer after the instrument has
            // rendered, so they are collected here as (clip slot, local0, span, base).
            let mut audio: [(u16, f64, f64, f64); 4] = [(0, 0.0, 0.0, 0.0); 4];
            let mut audio_n = 0;
            let mut ended = false;
            if span > 0.0 {
                if let Some(s) = tr.playing {
                    if let Some(c) = &tr.clips[s as usize] {
                        let local = clock - tr.origin;
                        if c.audio.is_some() {
                            audio[0] = (s, local, span, 0.0);
                            audio_n = 1;
                        } else {
                            gather(c, local, span, 0.0, tps, n, evs);
                        }
                        tr.clip_tick = c.position(local).map_or(-1, |x| x as i32);
                        // A one-shot clip that has played to its end stops its track.
                        if c.ended(local + span) {
                            ended = true;
                        }
                        // Session Follow Action: advance to another clip or stop after `after` ticks.
                        let fa = c.follow_action;
                        if fa != FollowAction::None {
                            let after = if c.follow_after_ticks > 0 { c.follow_after_ticks as f64 } else { c.len as f64 };
                            if local + span >= after - EPS {
                                let next_slot: Option<u16> = match fa {
                                    FollowAction::Next => ((s as usize + 1)..MAX_SCENES).find(|&i| tr.clips[i].is_some()).map(|i| i as u16),
                                    FollowAction::Previous => (0..s as usize).rev().find(|&i| tr.clips[i].is_some()).map(|i| i as u16),
                                    FollowAction::First => (0..MAX_SCENES).find(|&i| tr.clips[i].is_some()).map(|i| i as u16),
                                    FollowAction::Again => Some(s),
                                    FollowAction::Any => {
                                        let count = tr.clips.iter().take(MAX_SCENES).filter(|x| x.is_some()).count();
                                        if count == 0 {
                                            None
                                        } else {
                                            let seed = (clock.to_bits() ^ (t as u64).wrapping_mul(0x9E37_79B9) ^ (s as u64).wrapping_mul(0x85EB_CA6B)) as usize;
                                            let pick = seed % count;
                                            tr.clips.iter().take(MAX_SCENES).enumerate().filter(|(_, x)| x.is_some()).nth(pick).map(|(i, _)| i as u16)
                                        }
                                    }
                                    FollowAction::Stop | FollowAction::None => None,
                                };
                                if let Some(ns) = next_slot {
                                    tr.pending_off = true;
                                    tr.playing = Some(ns);
                                    tr.origin = clock + span;
                                    ended = false;
                                } else {
                                    ended = true;
                                }
                            }
                        }
                    }
                } else if tr.follows_arr {
                    let (s0, s1) = (song, song + span);
                    for a in &tr.arr[..tr.arr_len] {
                        let (start, end) = (a.start as f64, a.start as f64 + a.len as f64);
                        let (x0, x1) = (s0.max(start), s1.min(end));
                        if x1 > x0
                            && let Some(c) = &tr.clips[a.slot as usize]
                        {
                            if c.audio.is_some() {
                                if audio_n < audio.len() {
                                    audio[audio_n] = (a.slot, x0 - start, x1 - x0, x0 - s0);
                                    audio_n += 1;
                                }
                            } else {
                                gather(c, x0 - start, x1 - x0, x0 - s0, tps, n, evs);
                            }
                        }
                        if end >= s0 && end < s1 {
                            evs.push(offset(end - s0, tps, n), ORDER_ALL_OFF, 0, 0);
                        }
                    }
                }
            }
            if let Some(inst) = tr.instrument.as_mut() {
                let count = finalize(evs, &mut tr.held, tr.channel, &mut midi[..]);
                let mctx = MidiCtx {
                    tick: if tr.follows_arr { song } else { clock },
                    tps,
                    frames: n as u32,
                    channel: tr.channel,
                };
                crate::midi::run_chain(&midi[..count], &mut tr.midi_fx[..tr.midi_count], &mut tr.guard, midi_bufs, &mctx);
                if inst.on {
                    inst.dev.process(midi_bufs[2].as_slice(), l, r, &ctx);
                }
            } else {
                evs.len = 0;
                tr.held = [0; 2];
            }
            let st = &mut stretch[t];
            let mut stretched = false;
            let mut unwarped = false;
            for &(slot, local0, sp, base) in &audio[..audio_n] {
                let Some(c) = &tr.clips[slot as usize] else { continue };
                let key = (slot, &**c as *const Clip as usize);
                let stretch = c.stretched(tps, sr);
                stretched |= stretch;
                let is_unwarped = c.region.warp.is_empty() && !c.fit && c.slices.at.is_empty();
                unwarped |= is_unwarped;
                match &c.audio {
                    Some(AudioData::Resident(s)) if stretch => {
                        play_stretched(st, key, c, &mut Resident(s), s.frames() as f64, sr, 1.0, local0, sp, base, tps, l, r);
                    }
                    Some(AudioData::Resident(s)) => {
                        play_audio(c, s, local0, sp, base, tps, sr, key, &mut tr.unwarped, l, r);
                    }
                    Some(AudioData::Streamed(src)) => {
                        let j = bind_window(&mut tr.win_src, &mut tr.win_used, src.id, run_id);
                        let w = &windows[t * WINDOWS_PER_TRACK + j];
                        misses += if stretch {
                            let mut input = Streamed { src, w, asked: false };
                            play_stretched(st, key, c, &mut input, src.frames as f64, src.rate, src.rate / sr, local0, sp, base, tps, l, r)
                        } else {
                            play_stream(c, src, w, local0, sp, base, tps, sr, key, &mut tr.unwarped, l, r)
                        };
                    }
                    None => {}
                }
            }
            if !stretched {
                st.stop();
            }
            if !unwarped {
                tr.unwarped.reset();
            }
            if ended {
                tr.playing = None;
                tr.pending_off = true;
            }
            run_chain(&mut tr.fx[..tr.fx_count], l, r, &ctx, &mut nonfinite);
            let any_pre = return_pre_fader.iter().any(|&x| x);
            if any_pre {
                pdc_pre[t].write(l, r);
            }
            let audible = if *cue_out { !tr.mute } else { !tr.mute && (!any_solo || tr.solo) };
            let target = if audible { tr.volume } else { 0.0 };
            let (pl, pr) = fader(tr, target, k, l, r, &mut nonfinite);
            // Through the track's compensation delay (see pdc.rs).
            pdc[t].write(l, r);
            let (dl, dr) = (&mut dly_l[..n], &mut dly_r[..n]);
            // Sends: both post-fader and pre-fader are delay-compensated to plan.send[t]
            // so returns hear every track aligned even when track latencies differ.
            let mut read = false;
            let mut pre_read = false;
            for j in 0..MAX_RETURNS {
                let want = tr.sends[j];
                if want == 0.0 && tr.send_cur[j] == 0.0 {
                    continue;
                }
                if return_pre_fader[j] {
                    if !pre_read {
                        pdc_pre[t].read(plan.send[t] as usize, &mut pre_l[..n], &mut pre_r[..n]);
                        pre_read = true;
                    }
                    send_into(&mut tr.send_cur[j], want, k, &pre_l[..n], &pre_r[..n], &mut ret_l[j][..n], &mut ret_r[j][..n]);
                } else {
                    if !read {
                        pdc[t].read(plan.send[t] as usize, dl, dr);
                        read = true;
                    }
                    send_into(&mut tr.send_cur[j], want, k, dl, dr, &mut ret_l[j][..n], &mut ret_r[j][..n]);
                }
            }
            pdc[t].read(plan.direct[t] as usize, dl, dr);
            add(dl, dr, &mut mix_l[..n], &mut mix_r[..n], 1.0);
            if *cue_out && tr.solo {
                add(dl, dr, &mut cue_l[..n], &mut cue_r[..n], 1.0);
            }
            meter(&shared.tracks[t], pl, pr);
        }

        // Delay track feeds entering returns that also receive forward-chained returns,
        // so all signals entering return j are time-aligned at T + entry[j].
        for j in 0..MAX_RETURNS {
            if plan.ret_in[j] > 0 {
                let l = &mut ret_l[j][..n];
                let r = &mut ret_r[j][..n];
                pdc_ret_in[j].write(l, r);
                pdc_ret_in[j].read(plan.ret_in[j] as usize, l, r);
            }
        }

        // Returns: their effect chain and fader, forward-only sends into later returns
        // (guarantees no feedback cycles), then into the master. Solo does not silence them.
        for j in 0..MAX_RETURNS {
            let tr = &mut tracks[RETURN0 + j];
            let (head_l, tail_l) = ret_l.split_at_mut(j + 1);
            let (head_r, tail_r) = ret_r.split_at_mut(j + 1);
            let l = &mut head_l[j][..n];
            let r = &mut head_r[j][..n];
            run_chain(&mut tr.fx[..tr.fx_count], l, r, &ctx, &mut nonfinite);
            let target = if tr.mute { 0.0 } else { tr.volume };
            let (pl, pr) = fader(tr, target, k, l, r, &mut nonfinite);
            let line = &mut pdc[MAX_TRACKS + j];
            line.write(l, r);
            let (dl, dr) = (&mut dly_l[..n], &mut dly_r[..n]);
            let mut my_entry = 0u32;
            for src in 0..j {
                if ret_edges[src][j] {
                    my_entry = my_entry.max(plan.ret_in[src] + lr[src]);
                }
            }
            let my_out = my_entry + lr[j];
            for (offset, (dst_l, dst_r)) in tail_l.iter_mut().zip(tail_r.iter_mut()).enumerate() {
                let dest = j + 1 + offset;
                let want = tr.sends[dest];
                if want == 0.0 && tr.send_cur[dest] == 0.0 {
                    continue;
                }
                let wait = plan.ret_in[dest].saturating_sub(my_out) as usize;
                if wait == 0 {
                    send_into(&mut tr.send_cur[dest], want, k, l, r, &mut dst_l[..n], &mut dst_r[..n]);
                } else {
                    line.read(wait, dl, dr);
                    send_into(&mut tr.send_cur[dest], want, k, dl, dr, &mut dst_l[..n], &mut dst_r[..n]);
                }
            }
            line.read(plan.ret[j] as usize, dl, dr);
            add(dl, dr, &mut mix_l[..n], &mut mix_r[..n], 1.0);
            meter(&shared.tracks[RETURN0 + j], pl, pr);
        }

        // Master: effect chain, fader, limiter.
        let master = &mut tracks[MASTER];
        let l = &mut mix_l[..n];
        let r = &mut mix_r[..n];
        run_chain(&mut master.fx[..master.fx_count], l, r, &ctx, &mut nonfinite);
        let target = if master.mute { 0.0 } else { master.volume };
        let ol = &mut out_l[off..off + n];
        let or = &mut out_r[off..off + n];
        ol.fill(0.0);
        or.fill(0.0);
        let pre = l.iter().chain(r.iter()).fold(0f32, |m, x| m.max(x.abs()));
        if pre.is_finite() {
            shared.master_in_peak.fetch_max(pre.to_bits(), Relaxed);
        }
        fader(master, target, k, l, r, &mut nonfinite);
        freeze.process(l, r);
        add(l, r, ol, or, 1.0);
        let (mut pl, mut pr) = (0f32, 0f32);
        let (mut lim_low, mut limited) = (1f32, 0u64);
        let safety0 = limiter.safety;
        for (a, b) in ol.iter_mut().zip(or.iter_mut()) {
            let (x, y, g) = limiter.tick(*a, *b);
            *a = x;
            *b = y;
            lim_low = lim_low.min(g);
            limited += (g < 0.988_553) as u64;
            pl = pl.max(a.abs());
            pr = pr.max(b.abs());
        }
        meter(&shared.tracks[MASTER], pl, pr);
        shared.limiter_min_gain.fetch_min(lim_low.to_bits(), Relaxed);
        shared.limiter_meter.fetch_min(lim_low.to_bits(), Relaxed);
        if limiter.safety > safety0 {
            shared.limiter_safety.fetch_add(limiter.safety - safety0, Relaxed);
        }
        if limited > 0 {
            shared.limited_frames.fetch_add(limited, Relaxed);
        }
        if nonfinite > 0 {
            shared.nonfinite.fetch_add(nonfinite, Relaxed);
        }
        if misses > 0 {
            shared.stream_misses.fetch_add(misses, Relaxed);
        }
        for b in midi_bufs.iter_mut() {
            evs.dropped += std::mem::take(&mut b.dropped);
        }
        if evs.dropped > 0 {
            shared.dropped_events.fetch_add(evs.dropped, Relaxed);
            evs.dropped = 0;
        }
    }

    fn publish(&self) {
        let s = &self.shared;
        s.playing.store(self.playing, Relaxed);
        s.song_pos.store(self.song.to_bits(), Relaxed);
        s.heard_pos.store(self.heard_pos().to_bits(), Relaxed);
        s.output_latency.store(self.latency_frames() as u32, Relaxed);
        s.pdc_clamped.store(self.plan.clamped, Relaxed);
        for (tr, ts) in self.tracks.iter().zip(s.tracks.iter()) {
            ts.playing_slot.store(tr.playing.map_or(-1, |p| p as i32), Relaxed);
            ts.queued.store(
                match tr.queued {
                    None => -1,
                    Some(Queued::Stop) => -2,
                    Some(Queued::Slot(s)) => s as i32,
                },
                Relaxed,
            );
            ts.clip_tick.store(tr.clip_tick, Relaxed);
            ts.follows_arr.store(tr.follows_arr, Relaxed);
        }
    }
}

/// Adds an audio clip into `l`/`r` for the clip-local range starting at `local0` and
/// `span` ticks long (wrapping at the clip end), `base` ticks after the run start.
/// Output sample `i` sits at run tick `i * tps`. The sample is read band-limited (see
/// [`crate::interp`]) and faded out over [`AUDIO_FADE`] frames before the clip end and
/// before the sample end.
#[allow(clippy::too_many_arguments)]
fn play_audio(clip: &Clip, s: &Sample, local0: f64, span: f64, base: f64, tps: f64, sr: f64, key: (u16, usize), cursor: &mut UnwarpedCursor, l: &mut [f32], r: &mut [f32]) {
    let frames = s.frames();
    if frames < 2 || tps <= 0.0 {
        return;
    }
    let n = l.len().min(r.len());
    let len = clip.len as f64;
    let last = (frames - 1) as f64;
    let i0 = ((base / tps) - EPS).ceil().max(0.0) as usize;
    let i1 = ((((base + span) / tps) - EPS).ceil().max(0.0) as usize).min(n);
    let is_unwarped = clip.region.warp.is_empty() && !clip.fit && clip.slices.at.is_empty();
    let mut reads = [Read::default(); MAX_READS];
    for i in i0..i1 {
        let Some((local, lap)) = clip.position_lap(local0 + i as f64 * tps - base) else { continue };
        // Resident samples are at the engine's rate: one frame per output frame.
        let count = if is_unwarped {
            reads[0] = Read { pos: cursor.next(key, local, lap, tps, 1.0), speed: 1.0, gain: 1.0 };
            1
        } else {
            clip.reads(local, tps, frames as f64, sr, 1.0, &mut reads).0
        };
        let clip_end = (len - local) / tps;
        for rd in &reads[..count] {
            let (pos, rate) = (rd.pos, rd.speed);
            if pos < 0.0 || pos >= last {
                continue;
            }
            let (first, taps, sc) = crate::interp::taps(pos, rate);
            let lo = first.max(0) as usize;
            let hi = (first + taps as i64).clamp(0, frames as i64) as usize;
            if lo >= hi {
                continue;
            }
            let (a, b) = crate::interp::sum(pos, lo as i64, sc, &s.l[lo..hi], &s.r[lo..hi]);
            let to_end = clip_end.min((last - pos) / rate.max(EPS));
            let g = if to_end < AUDIO_FADE { clip.gain * (to_end / AUDIO_FADE) as f32 } else { clip.gain } * rd.gain;
            l[i] += a * g;
            r[i] += b * g;
        }
    }
}

/// File frames of a resident sample for the stretch.
struct Resident<'a>(&'a Sample);

impl Input for Resident<'_> {
    #[inline]
    fn fill(&mut self, k: i64, l: &mut [f32], r: &mut [f32]) -> bool {
        let s = self.0;
        let frames = s.frames() as i64;
        for (j, (a, b)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
            let i = k + j as i64;
            (*a, *b) = if i >= 0 && i < frames { (s.l[i as usize], s.r[i as usize]) } else { (0.0, 0.0) };
        }
        true
    }
}

/// File frames of a streamed sample for the stretch: from the head or the window.
struct Streamed<'a> {
    src: &'a StreamSource,
    w: &'a Window,
    asked: bool,
}

impl Input for Streamed<'_> {
    #[inline]
    fn fill(&mut self, k: i64, l: &mut [f32], r: &mut [f32]) -> bool {
        let frames = self.src.frames as i64;
        let n = l.len().min(r.len()) as i64;
        // Outside the file: silence.
        let a = k.clamp(0, frames);
        let b = (k + n).clamp(0, frames);
        for j in 0..n {
            let i = k + j;
            if i < a || i >= b {
                l[j as usize] = 0.0;
                r[j as usize] = 0.0;
            }
        }
        if a >= b {
            return true;
        }
        let (lo, hi) = ((a - k) as usize, (b - k) as usize);
        let (l, r) = (&mut l[lo..hi], &mut r[lo..hi]);
        let (src, w) = (self.src, self.w);
        if src.head_into(a as u64, l, r) || w.read_into(src.id, a as u64, l, r) {
            return true;
        }
        for j in 0..l.len() {
            let Some((x, y)) = src.head_frame(a as u64 + j as u64).or_else(|| w.read(src.id, a as u64 + j as u64)) else { return false };
            l[j] = x;
            r[j] = y;
        }
        true
    }
}

/// Like [`play_audio`] for a clip in Complex mode: the file comes through the track's
/// stretcher. `rate` is the frame rate of the data, `native` its frames per output frame
/// at the file's own speed. Returns how many output frames had no file data.
#[allow(clippy::too_many_arguments)]
fn play_stretched<I: Input + MaybeStream>(
    st: &mut Stretcher,
    key: (u16, usize),
    clip: &Clip,
    input: &mut I,
    frames: f64,
    rate: f64,
    native: f64,
    local0: f64,
    span: f64,
    base: f64,
    tps: f64,
    l: &mut [f32],
    r: &mut [f32],
) -> u64 {
    if frames < 2.0 || tps <= 0.0 || native <= 0.0 {
        return 0;
    }
    let n = l.len().min(r.len());
    let len = clip.len as f64;
    let i0 = ((base / tps) - EPS).ceil().max(0.0) as usize;
    let i1 = ((((base + span) / tps) - EPS).ceil().max(0.0) as usize).min(n);
    if i0 >= i1 {
        return 0;
    }
    let at = |t: f64| -> Option<At> {
        let (x, lap) = clip.position_lap(t)?;
        let (pos, speed) = clip.frame_at(x, tps, frames, rate, native);
        Some(At { pos, speed, lap })
    };
    let reg = &clip.region;
    let (end, end_speed) = clip.frame_at(len, tps, frames, rate, native);
    let seam = Seam { start: clip.frame_at(reg.loop_start as f64, tps, frames, rate, native).0, end, looping: !reg.one_shot, fade: AUDIO_FADE * end_speed };
    let attacks = clip.stretch.as_ref().map_or(&[][..], |s| &s.attacks[..]);
    let sc = crate::stretch::Clip { at, seam, attacks, rate, native };
    st.begin(key, local0 + i0 as f64 * tps - base, tps);
    input.ask(st, &sc, rate);
    let hop_out = (crate::stretch::hop(st.frame_len()) as f64 / native).round() as u64;
    let mut misses = 0;
    for i in i0..i1 {
        let ((a, b), missed) = st.next(&sc, input);
        if missed {
            misses += hop_out;
        }
        let local = local0 + i as f64 * tps - base;
        let g = if reg.one_shot {
            let to_end = (len - (reg.start as f64 + local)) / tps;
            if to_end < AUDIO_FADE { clip.gain * (to_end.max(0.0) / AUDIO_FADE) as f32 } else { clip.gain }
        } else {
            clip.gain
        };
        l[i] += a * g;
        r[i] += b * g;
    }
    misses
}

/// Tells the stream window where the stretch reads next (nothing for a resident sample).
trait MaybeStream {
    fn ask<F: Fn(f64) -> Option<At>>(&mut self, _st: &Stretcher, _clip: &crate::stretch::Clip<F>, _rate: f64) {}
}

impl MaybeStream for Resident<'_> {}

impl MaybeStream for Streamed<'_> {
    fn ask<F: Fn(f64) -> Option<At>>(&mut self, st: &Stretcher, clip: &crate::stretch::Clip<F>, _rate: f64) {
        if self.asked {
            return;
        }
        if let Some(a) = st.anchor(clip)
            && a < (self.src.frames - 1) as f64
        {
            self.w.request(self.src.id, a.max(0.0) as u64);
            self.asked = true;
        }
    }
}

/// The track's stream window for `source`: the one already bound to it, otherwise the
/// one used least recently. Marks it used in run `run`.
fn bind_window(src: &mut [u64; WINDOWS_PER_TRACK], used: &mut [u64; WINDOWS_PER_TRACK], source: u64, run: u64) -> usize {
    let j = src.iter().position(|&s| s == source).unwrap_or_else(|| if used[0] <= used[1] { 0 } else { 1 });
    src[j] = source;
    used[j] = run;
    j
}

/// Like [`play_audio`] for a streamed clip: file frames come from the head or the
/// window and are read at the file's rate. Frames that are not there yet are left
/// silent; returns how many output frames that happened to.
#[allow(clippy::too_many_arguments)]
fn play_stream(
    clip: &Clip,
    src: &StreamSource,
    w: &Window,
    local0: f64,
    span: f64,
    base: f64,
    tps: f64,
    sr: f64,
    key: (u16, usize),
    cursor: &mut UnwarpedCursor,
    l: &mut [f32],
    r: &mut [f32],
) -> u64 {
    let frames = src.frames;
    if frames < 2 || tps <= 0.0 || sr <= 0.0 {
        return 0;
    }
    let n = l.len().min(r.len());
    let len = clip.len as f64;
    let last = (frames - 1) as f64;
    let i0 = ((base / tps) - EPS).ceil().max(0.0) as usize;
    let i1 = ((((base + span) / tps) - EPS).ceil().max(0.0) as usize).min(n);
    let is_unwarped = clip.region.warp.is_empty() && !clip.fit && clip.slices.at.is_empty();
    let native = src.rate / sr;
    // The frames one read needs: from the head or the window, or frame by frame from
    // both where the head ends.
    let mut bl = [0.0f32; crate::interp::MAX_TAPS];
    let mut br = [0.0f32; crate::interp::MAX_TAPS];
    let fetch = |k: u64, l: &mut [f32], r: &mut [f32]| -> bool {
        let n = l.len();
        if src.head_into(k, l, r) || w.read_into(src.id, k, l, r) {
            return true;
        }
        for j in 0..n {
            let Some((a, b)) = src.head_frame(k + j as u64).or_else(|| w.read(src.id, k + j as u64)) else { return false };
            l[j] = a;
            r[j] = b;
        }
        true
    };
    let mut asked = false;
    let mut misses = 0;
    let mut reads = [Read::default(); MAX_READS];
    for i in i0..i1 {
        let Some((local, lap)) = clip.position_lap(local0 + i as f64 * tps - base) else { continue };
        let (count, anchor) = if is_unwarped {
            let pos = cursor.next(key, local, lap, tps, native);
            reads[0] = Read { pos, speed: native, gain: 1.0 };
            (1, pos)
        } else {
            clip.reads(local, tps, frames as f64, src.rate, native, &mut reads)
        };
        if !asked && anchor >= 0.0 && anchor < last {
            // The window keeps what follows the earliest frame the reads may go back to.
            w.request(src.id, anchor as u64);
            asked = true;
        }
        let clip_end = (len - local) / tps;
        let mut missed = false;
        for rd in &reads[..count] {
            let (pos, rate) = (rd.pos, rd.speed);
            if pos < 0.0 || pos >= last {
                continue;
            }
            let (first, taps, sc) = crate::interp::taps(pos, rate);
            let lo = first.max(0) as u64;
            let hi = (first + taps as i64).clamp(0, frames as i64) as u64;
            if lo >= hi {
                continue;
            }
            let n = (hi - lo) as usize;
            if !fetch(lo, &mut bl[..n], &mut br[..n]) {
                missed = true;
                continue;
            }
            let (a, b) = crate::interp::sum(pos, lo as i64, sc, &bl[..n], &br[..n]);
            let to_end = clip_end.min((last - pos) / rate.max(EPS));
            let g = if to_end < AUDIO_FADE { clip.gain * (to_end / AUDIO_FADE) as f32 } else { clip.gain } * rd.gain;
            l[i] += a * g;
            r[i] += b * g;
        }
        misses += u64::from(missed);
    }
    misses
}

fn run_chain(chain: &mut [Option<DeviceSlot>], l: &mut [f32], r: &mut [f32], ctx: &ProcessCtx, nonfinite: &mut u64) {
    for d in chain.iter_mut().flatten() {
        if d.on {
            d.dev.process(&[], l, r, ctx);
            sanitize_block(l, r, nonfinite);
        }
    }
}

/// Paranoid Live sanitizer: runs right after every device/AU so a single bad plugin
/// spitting NaN, Inf or extreme spikes (> +36 dBFS) never poisons downstream filters,
/// delays, reverbs or the Master Limiter.
#[inline]
fn sanitize_block(l: &mut [f32], r: &mut [f32], nonfinite: &mut u64) {
    const MAX_ABS: f32 = 63.095_734; // +36 dBFS
    let mut bad = false;
    for (a, b) in l.iter_mut().zip(r.iter_mut()) {
        if !a.is_finite() || a.abs() > MAX_ABS {
            *a = 0.0;
            bad = true;
        }
        if !b.is_finite() || b.abs() > MAX_ABS {
            *b = 0.0;
            bad = true;
        }
    }
    if bad {
        *nonfinite += 1;
    }
}

/// Fixed stereo ring buffer on the master (8 seconds pre-allocated, zero audio-thread
/// allocations) for Octatrack-style Live Freeze / Capture Looping.
struct FreezeBuffer {
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    write: usize,
    on: bool,
    start: usize,
    len: usize,
    pos: usize,
    mix: f32,
    xfade_step: f32,
}

impl FreezeBuffer {
    fn new(sr: f32) -> Self {
        let cap = (sr.max(8_000.0) * 16.0) as usize;
        let xfade_len = (sr.max(8_000.0) * 0.004).max(32.0);
        FreezeBuffer {
            buf_l: vec![0.0; cap],
            buf_r: vec![0.0; cap],
            write: 0,
            on: false,
            start: 0,
            len: 1,
            pos: 0,
            mix: 0.0,
            xfade_step: 1.0 / xfade_len,
        }
    }

    fn set(&mut self, on: bool, bars: f32, bpm: f32, sr: f32) {
        if on {
            let cap = self.buf_l.len();
            let want = (bars.clamp(0.25, 8.0) * 4.0 * 60.0 / bpm.max(20.0) * sr).round() as usize;
            self.len = want.clamp(1024, cap);
            self.start = (self.write + cap - self.len) % cap;
            self.pos = 0;
            self.on = true;
        } else {
            self.on = false;
        }
    }

    #[inline]
    fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let cap = self.buf_l.len();
        if !self.on && self.mix <= 0.0 {
            for (a, b) in l.iter().zip(r.iter()) {
                self.buf_l[self.write] = *a;
                self.buf_r[self.write] = *b;
                self.write += 1;
                if self.write == cap {
                    self.write = 0;
                }
            }
            return;
        }
        let fade = 64usize.min(self.len / 4).max(1);
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            let (dry_l, dry_r) = (*a, *b);
            if !self.on {
                self.buf_l[self.write] = dry_l;
                self.buf_r[self.write] = dry_r;
                self.write += 1;
                if self.write == cap {
                    self.write = 0;
                }
                self.mix = (self.mix - self.xfade_step).max(0.0);
            } else {
                self.mix = (self.mix + self.xfade_step).min(1.0);
            }
            let idx = (self.start + self.pos) % cap;
            let mut g = 1.0f32;
            if self.pos < fade {
                g = self.pos as f32 / fade as f32;
            } else if self.len - self.pos <= fade {
                g = (self.len - self.pos) as f32 / fade as f32;
            }
            let wet_l = self.buf_l[idx] * g;
            let wet_r = self.buf_r[idx] * g;
            *a = dry_l * (1.0 - self.mix) + wet_l * self.mix;
            *b = dry_r * (1.0 - self.mix) + wet_r * self.mix;
            self.pos += 1;
            if self.pos >= self.len {
                self.pos = 0;
            }
        }
    }
}

/// Applies the smoothed fader and balance in place and returns the post-fader peaks.
/// A buffer holding NaN or infinity is replaced with silence.
fn fader(tr: &mut Track, target: f32, k: f32, l: &mut [f32], r: &mut [f32], nonfinite: &mut u64) -> (f32, f32) {
    let mut sum = 0.0f32;
    for (a, b) in l.iter().zip(r.iter()) {
        sum += a.abs() + b.abs();
    }
    if !sum.is_finite() {
        l.fill(0.0);
        r.fill(0.0);
        *nonfinite += 1;
    }
    let (mut pl, mut pr) = (0f32, 0f32);
    for (a, b) in l.iter_mut().zip(r.iter_mut()) {
        tr.gain_cur = target + (tr.gain_cur - target) * k;
        // Land exactly on the target, so a fader at zero gives true digital silence.
        if (tr.gain_cur - target).abs() < 1e-7 {
            tr.gain_cur = target;
        }
        tr.pan_cur = tr.pan + (tr.pan_cur - tr.pan) * k;
        *a *= tr.gain_cur * (1.0 - tr.pan_cur).min(1.0);
        *b *= tr.gain_cur * (1.0 + tr.pan_cur).min(1.0);
        pl = pl.max(a.abs());
        pr = pr.max(b.abs());
    }
    (pl, pr)
}

fn add(l: &[f32], r: &[f32], dl: &mut [f32], dr: &mut [f32], g: f32) {
    for i in 0..l.len() {
        dl[i] += l[i] * g;
        dr[i] += r[i] * g;
    }
}

/// Adds the signal into a return's input at a smoothed send level.
fn send_into(cur: &mut f32, want: f32, k: f32, l: &[f32], r: &[f32], dl: &mut [f32], dr: &mut [f32]) {
    for i in 0..l.len() {
        *cur = want + (*cur - want) * k;
        if (*cur - want).abs() < 1e-7 {
            *cur = want;
        }
        dl[i] += l[i] * *cur;
        dr[i] += r[i] * *cur;
    }
}

fn meter(ts: &TrackShared, pl: f32, pr: f32) {
    // Non-negative floats order like their bit patterns, so fetch_max works on the bits.
    ts.peak_l.fetch_max(pl.to_bits(), Relaxed);
    ts.peak_r.fetch_max(pr.to_bits(), Relaxed);
}
