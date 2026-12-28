//! Audio Unit hosting (AUv2 C API, also reaches AUv3 units through the system bridge).
//!
//! The plugin renders on the engine's audio thread through `AudioUnitRender`. Tempo,
//! song position and play state reach it through the host callbacks, which read a
//! snapshot the engine writes just before each render on the same thread.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::device::{Device, MidiEvent, ProcessCtx};
use crate::engine::BLOCK;

type OSStatus = i32;
type AudioUnit = *mut c_void;
type AudioComponent = *mut c_void;

pub const TYPE_INSTRUMENT: u32 = u32::from_be_bytes(*b"aumu");
pub const TYPE_EFFECT: u32 = u32::from_be_bytes(*b"aufx");
pub const TYPE_MUSIC_EFFECT: u32 = u32::from_be_bytes(*b"aumf");
pub const TYPE_GENERATOR: u32 = u32::from_be_bytes(*b"augn");

const SCOPE_GLOBAL: u32 = 0;
const SCOPE_INPUT: u32 = 1;
const SCOPE_OUTPUT: u32 = 2;
const PROP_STREAM_FORMAT: u32 = 8;
const PROP_MAX_FRAMES: u32 = 14;
const PROP_SET_RENDER_CALLBACK: u32 = 23;
const PROP_HOST_CALLBACKS: u32 = 27;
const PROP_LATENCY: u32 = 12;
const FORMAT_LPCM: u32 = u32::from_be_bytes(*b"lpcm");
/// Float | Packed | NonInterleaved.
const FLAGS_FLOAT_NONINTERLEAVED: u32 = 1 | 8 | 32;
const TIMESTAMP_SAMPLE_TIME_VALID: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct AudioComponentDescription {
    pub component_type: u32,
    pub sub_type: u32,
    pub manufacturer: u32,
    pub flags: u32,
    pub flags_mask: u32,
}

#[repr(C)]
struct StreamFormat {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    channels: u32,
    byte_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct StereoBufferList {
    count: u32,
    buffers: [AudioBuffer; 2],
}

#[repr(C)]
#[derive(Default)]
struct SmpteTime {
    subframes: i16,
    subframe_divisor: i16,
    counter: u32,
    kind: u32,
    flags: u32,
    hours: i16,
    minutes: i16,
    seconds: i16,
    frames: i16,
}

#[repr(C)]
#[derive(Default)]
struct AudioTimeStamp {
    sample_time: f64,
    host_time: u64,
    rate_scalar: f64,
    word_clock_time: u64,
    smpte: SmpteTime,
    flags: u32,
    reserved: u32,
}

type RenderCallback =
    extern "C" fn(*mut c_void, *mut u32, *const AudioTimeStamp, u32, u32, *mut StereoBufferList) -> OSStatus;

#[repr(C)]
struct RenderCallbackStruct {
    proc_: Option<RenderCallback>,
    ref_con: *mut c_void,
}

type BeatAndTempoProc = extern "C" fn(*mut c_void, *mut f64, *mut f64) -> OSStatus;
type MusicalTimeProc = extern "C" fn(*mut c_void, *mut u32, *mut f32, *mut u32, *mut f64) -> OSStatus;
type TransportProc = extern "C" fn(*mut c_void, *mut u8, *mut u8, *mut f64, *mut u8, *mut f64, *mut f64) -> OSStatus;
type TransportProc2 =
    extern "C" fn(*mut c_void, *mut u8, *mut u8, *mut u8, *mut f64, *mut u8, *mut f64, *mut f64) -> OSStatus;

#[repr(C)]
struct HostCallbackInfo {
    user_data: *mut c_void,
    beat_and_tempo: Option<BeatAndTempoProc>,
    musical_time: Option<MusicalTimeProc>,
    transport: Option<TransportProc>,
    transport2: Option<TransportProc2>,
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(after: AudioComponent, desc: *const AudioComponentDescription) -> AudioComponent;
    fn AudioComponentInstanceNew(comp: AudioComponent, out: *mut AudioUnit) -> OSStatus;
    fn AudioComponentInstanceDispose(unit: AudioUnit) -> OSStatus;
    fn AudioUnitInitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitUninitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitSetProperty(unit: AudioUnit, id: u32, scope: u32, element: u32, data: *const c_void, size: u32) -> OSStatus;
    fn AudioUnitRender(
        unit: AudioUnit,
        flags: *mut u32,
        ts: *const AudioTimeStamp,
        bus: u32,
        frames: u32,
        data: *mut StereoBufferList,
    ) -> OSStatus;
    fn MusicDeviceMIDIEvent(unit: AudioUnit, status: u32, d1: u32, d2: u32, offset: u32) -> OSStatus;
    fn AudioUnitGetProperty(unit: AudioUnit, id: u32, scope: u32, element: u32, data: *mut c_void, size: *mut u32) -> OSStatus;
    fn AudioUnitAddPropertyListener(unit: AudioUnit, id: u32, proc_: PropertyListener, user: *mut c_void) -> OSStatus;
    fn AudioUnitRemovePropertyListenerWithUserData(unit: AudioUnit, id: u32, proc_: PropertyListener, user: *mut c_void) -> OSStatus;
}

type PropertyListener = extern "C" fn(*mut c_void, AudioUnit, u32, u32, u32);

/// Everything the C callbacks read. Boxed so its address is stable.
struct Io {
    ctx: ProcessCtx,
    last_playing: bool,
    changed: bool,
    input: Box<[[f32; BLOCK]; 2]>,
    input_frames: u32,
}

/// The unit's latency in frames, read when it opens and whenever it says it changed. A
/// box of its own: the change notification may come on another thread while the audio
/// thread renders, and it only touches this.
struct Latency {
    frames: AtomicU32,
    sr: f64,
}

/// Reads the unit's latency. Off the audio thread (open, or the unit's property-change
/// notification).
fn read_latency(unit: AudioUnit, lat: &Latency) {
    let mut secs = 0f64;
    let mut size = size_of::<f64>() as u32;
    // SAFETY: a valid unit and an f64 out-parameter of the size given.
    let st = unsafe { AudioUnitGetProperty(unit, PROP_LATENCY, SCOPE_GLOBAL, 0, &mut secs as *mut f64 as *mut c_void, &mut size) };
    let frames = if st == 0 && secs.is_finite() && secs > 0.0 { (secs * lat.sr).round().min(u32::MAX as f64) as u32 } else { 0 };
    lat.frames.store(frames, Relaxed);
}

extern "C" fn cb_latency_changed(user: *mut c_void, unit: AudioUnit, id: u32, _scope: u32, _element: u32) {
    // SAFETY: user data is the plugin's boxed Latency, alive until the listener is removed.
    if id == PROP_LATENCY
        && let Some(lat) = unsafe { (user as *const Latency).as_ref() }
    {
        read_latency(unit, lat);
    }
}

pub struct AuPlugin {
    unit: AudioUnit,
    is_instrument: bool,
    takes_midi: bool,
    takes_input: bool,
    io: Box<Io>,
    latency: Box<Latency>,
    sample_time: f64,
    pub errors: u64,
}

// SAFETY: an AudioUnit instance may be rendered on one thread while the UI thread
// reads properties or shows its view; that is the Audio Unit hosting contract.
unsafe impl Send for AuPlugin {}

fn check(what: &str, s: OSStatus) -> Result<(), String> {
    if s == 0 { Ok(()) } else { Err(format!("{what} failed (OSStatus {s})")) }
}

fn fourcc(v: u32) -> String {
    v.to_be_bytes().iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' }).collect()
}

impl AuPlugin {
    /// Instantiates and initializes the unit. Call off the audio thread.
    pub fn open(desc: AudioComponentDescription, sr: f32) -> Result<AuPlugin, String> {
        let kind = desc.component_type;
        let is_instrument = kind == TYPE_INSTRUMENT || kind == TYPE_GENERATOR;
        let takes_midi = kind == TYPE_INSTRUMENT || kind == TYPE_MUSIC_EFFECT;
        let takes_input = kind == TYPE_EFFECT || kind == TYPE_MUSIC_EFFECT;
        if !(is_instrument || takes_input) {
            return Err(format!("unsupported Audio Unit type '{}'", fourcc(kind)));
        }
        // SAFETY: plain AudioToolbox calls with valid pointers; failures are checked.
        unsafe {
            let comp = AudioComponentFindNext(std::ptr::null_mut(), &desc);
            if comp.is_null() {
                return Err(format!(
                    "Audio Unit {}/{}/{} not found",
                    fourcc(desc.component_type),
                    fourcc(desc.sub_type),
                    fourcc(desc.manufacturer)
                ));
            }
            let mut unit: AudioUnit = std::ptr::null_mut();
            check("AudioComponentInstanceNew", AudioComponentInstanceNew(comp, &mut unit))?;
            let mut p = AuPlugin {
                unit,
                is_instrument,
                takes_midi,
                takes_input,
                io: Box::new(Io {
                    ctx: ProcessCtx::stopped(sr, 120.0),
                    last_playing: false,
                    changed: false,
                    input: Box::new([[0.0; BLOCK]; 2]),
                    input_frames: 0,
                }),
                latency: Box::new(Latency { frames: AtomicU32::new(0), sr: sr as f64 }),
                sample_time: 0.0,
                errors: 0,
            };
            // From here on, Drop disposes the instance if a step fails.
            p.configure(sr)?;
            Ok(p)
        }
    }

    unsafe fn set<T>(&self, id: u32, scope: u32, v: &T) -> OSStatus {
        unsafe { AudioUnitSetProperty(self.unit, id, scope, 0, v as *const T as *const c_void, size_of::<T>() as u32) }
    }

    unsafe fn configure(&mut self, sr: f32) -> Result<(), String> {
        let fmt = StreamFormat {
            sample_rate: sr as f64,
            format_id: FORMAT_LPCM,
            format_flags: FLAGS_FLOAT_NONINTERLEAVED,
            bytes_per_packet: 4,
            frames_per_packet: 1,
            bytes_per_frame: 4,
            channels_per_frame: 2,
            bits_per_channel: 32,
            reserved: 0,
        };
        let max_frames: u32 = BLOCK as u32;
        let user = &mut *self.io as *mut Io as *mut c_void;
        let host = HostCallbackInfo {
            user_data: user,
            beat_and_tempo: Some(cb_beat_and_tempo),
            musical_time: Some(cb_musical_time),
            transport: Some(cb_transport),
            transport2: Some(cb_transport2),
        };
        unsafe {
            check("set output format", self.set(PROP_STREAM_FORMAT, SCOPE_OUTPUT, &fmt))?;
            if self.takes_input {
                check("set input format", self.set(PROP_STREAM_FORMAT, SCOPE_INPUT, &fmt))?;
                let cb = RenderCallbackStruct { proc_: Some(cb_input), ref_con: user };
                check("set input callback", self.set(PROP_SET_RENDER_CALLBACK, SCOPE_INPUT, &cb))?;
            }
            check("set max frames", self.set(PROP_MAX_FRAMES, SCOPE_GLOBAL, &max_frames))?;
            // Some units do not care about host callbacks; that is not an error.
            let _ = self.set(PROP_HOST_CALLBACKS, SCOPE_GLOBAL, &host);
            check("AudioUnitInitialize", AudioUnitInitialize(self.unit))?;
            read_latency(self.unit, &self.latency);
            // A unit that cannot notify keeps the latency read here.
            let lat = &*self.latency as *const Latency as *mut c_void;
            let _ = AudioUnitAddPropertyListener(self.unit, PROP_LATENCY, cb_latency_changed, lat);
        }
        Ok(())
    }

    pub fn is_instrument(&self) -> bool {
        self.is_instrument
    }

    /// The `AudioComponentInstance`, for the UI to build the plugin's view.
    pub fn raw_unit(&self) -> *mut c_void {
        self.unit
    }
}

impl Drop for AuPlugin {
    fn drop(&mut self) {
        // SAFETY: the unit is ours and no longer rendered (it left the engine).
        unsafe {
            let lat = &*self.latency as *const Latency as *mut c_void;
            AudioUnitRemovePropertyListenerWithUserData(self.unit, PROP_LATENCY, cb_latency_changed, lat);
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
        }
    }
}

impl Device for AuPlugin {
    fn latency(&self) -> u32 {
        self.latency.frames.load(Relaxed)
    }

    fn process(&mut self, events: &[MidiEvent], left: &mut [f32], right: &mut [f32], ctx: &ProcessCtx) {
        let n = left.len().min(BLOCK);
        let io = &mut *self.io;
        io.ctx = *ctx;
        io.changed = ctx.playing != io.last_playing;
        io.last_playing = ctx.playing;
        if self.takes_input {
            io.input[0][..n].copy_from_slice(&left[..n]);
            io.input[1][..n].copy_from_slice(&right[..n]);
            io.input_frames = n as u32;
        }
        // SAFETY: the unit is initialized; buffers outlive the call.
        unsafe {
            if self.takes_midi {
                for e in events {
                    MusicDeviceMIDIEvent(self.unit, e.status as u32, e.d1 as u32, e.d2 as u32, e.offset.min(n as u32 - 1));
                }
            }
            let mut list = StereoBufferList {
                count: 2,
                buffers: [
                    AudioBuffer { channels: 1, byte_size: (n * 4) as u32, data: left.as_mut_ptr() as *mut c_void },
                    AudioBuffer { channels: 1, byte_size: (n * 4) as u32, data: right.as_mut_ptr() as *mut c_void },
                ],
            };
            let ts = AudioTimeStamp { sample_time: self.sample_time, flags: TIMESTAMP_SAMPLE_TIME_VALID, ..Default::default() };
            let mut flags = 0u32;
            let st = AudioUnitRender(self.unit, &mut flags, &ts, 0, n as u32, &mut list);
            if st != 0 {
                self.errors += 1;
                left.fill(0.0);
                right.fill(0.0);
            } else {
                // A unit may answer with its own buffers instead of filling ours.
                for (b, dst) in list.buffers.iter().zip([left.as_mut_ptr(), right.as_mut_ptr()]) {
                    if !b.data.is_null() && b.data as *mut f32 != dst {
                        std::ptr::copy_nonoverlapping(b.data as *const f32, dst, n);
                    }
                }
            }
        }
        self.sample_time += n as f64;
    }
}

fn io<'a>(user: *mut c_void) -> Option<&'a Io> {
    // SAFETY: user data is the plugin's boxed Io, alive while the unit exists.
    unsafe { (user as *const Io).as_ref() }
}

unsafe fn put<T>(p: *mut T, v: T) {
    if !p.is_null() {
        unsafe { *p = v };
    }
}

extern "C" fn cb_beat_and_tempo(user: *mut c_void, beat: *mut f64, tempo: *mut f64) -> OSStatus {
    let Some(io) = io(user) else { return -1 };
    unsafe {
        put(beat, io.ctx.ppq);
        put(tempo, io.ctx.bpm as f64);
    }
    0
}

extern "C" fn cb_musical_time(user: *mut c_void, to_next_beat: *mut u32, num: *mut f32, den: *mut u32, downbeat: *mut f64) -> OSStatus {
    let Some(io) = io(user) else { return -1 };
    let c = &io.ctx;
    let samples_per_beat = c.sr as f64 * 60.0 / c.bpm as f64;
    let frac = c.ppq.ceil() - c.ppq;
    unsafe {
        put(to_next_beat, (frac * samples_per_beat) as u32);
        put(num, 4.0);
        put(den, 4);
        put(downbeat, c.bar_ppq);
    }
    0
}

extern "C" fn cb_transport(
    user: *mut c_void,
    playing: *mut u8,
    changed: *mut u8,
    sample: *mut f64,
    cycling: *mut u8,
    cycle_start: *mut f64,
    cycle_end: *mut f64,
) -> OSStatus {
    cb_transport2(user, playing, std::ptr::null_mut(), changed, sample, cycling, cycle_start, cycle_end)
}

#[allow(clippy::too_many_arguments)]
extern "C" fn cb_transport2(
    user: *mut c_void,
    playing: *mut u8,
    recording: *mut u8,
    changed: *mut u8,
    sample: *mut f64,
    cycling: *mut u8,
    cycle_start: *mut f64,
    cycle_end: *mut f64,
) -> OSStatus {
    let Some(io) = io(user) else { return -1 };
    let c = &io.ctx;
    unsafe {
        put(playing, c.playing as u8);
        put(recording, 0);
        put(changed, io.changed as u8);
        put(sample, c.sample_pos);
        put(cycling, c.loop_on as u8);
        put(cycle_start, c.loop_start_ppq);
        put(cycle_end, c.loop_end_ppq);
    }
    0
}

extern "C" fn cb_input(
    user: *mut c_void,
    _flags: *mut u32,
    _ts: *const AudioTimeStamp,
    _bus: u32,
    frames: u32,
    data: *mut StereoBufferList,
) -> OSStatus {
    let Some(io) = io(user) else { return -1 };
    // SAFETY: the unit hands us a list with `count` buffers of `frames` floats.
    let Some(list) = (unsafe { data.as_mut() }) else { return -1 };
    let n = (frames as usize).min(io.input_frames as usize).min(BLOCK);
    let count = (list.count as usize).min(2);
    for ch in 0..count {
        let b = &mut list.buffers[ch];
        if b.data.is_null() {
            b.data = io.input[ch].as_ptr() as *mut c_void;
        } else {
            unsafe { std::ptr::copy_nonoverlapping(io.input[ch].as_ptr(), b.data as *mut f32, n) };
        }
        b.byte_size = (n * 4) as u32;
    }
    0
}
