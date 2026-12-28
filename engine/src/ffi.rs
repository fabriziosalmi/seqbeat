//! C interface used by the Swift app. Mirror of app/Sources/CSeqbeat/include/seqbeat.h.
//!
//! # Safety
//!
//! One contract covers every function here, so it is written once:
//! - call them from one thread only (the UI thread);
//! - `e` is null or a pointer returned by `sb_engine_new` and not yet passed to `sb_engine_free`;
//! - every other pointer is null or valid for the size the function writes or reads
//!   (`err` for `err_len` bytes, `notes` for `count` notes, `out` for one struct).
//!
//! The `sb_streamer_*` functions are the exception: they take an `SBStreamer`, not the
//! engine, and may be called from one other thread (the disk reader).
//!
//! Null pointers are rejected, not dereferenced.
#![allow(clippy::missing_safety_doc)]

use std::ffi::c_char;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use crate::device::DeviceKind;
use crate::device::DeviceSlot;
use crate::engine::{ArrClip, Clip, Cmd, MAX_TRACKS, NUM_BUSES, Note, Region, Sample, SliceLoop, Slices};
use crate::midi::{MAX_MIDI_FX, MidiSlot};
use crate::stream::{Request, StreamSource, Streamer};
use crate::host::AudioHost;

pub struct SBEngine {
    host: AudioHost,
}

#[repr(C)]
pub struct SBState {
    pub song_pos: f64,
    pub cpu_load: f32,
    pub cpu_peak: f32,
    pub sample_rate: u32,
    pub buffer_frames: u32,
    pub requested_frames: u32,
    pub playing: u8,
    pub _pad: [u8; 3],
    pub callbacks: u64,
    pub overruns: u64,
    pub nonfinite: u64,
    pub dropped_events: u64,
    pub stream_misses: u64,
    pub master_in_peak: f32,
    pub limiter_min_gain: f32,
    pub limited_frames: u64,
    pub device_errors: u64,
    /// Lowest master limiter gain since the last read.
    pub limiter_meter: f32,
    pub limiter_latency_frames: u32,
    pub limiter_safety: u64,
    /// Song position being heard: less the output latency while playing.
    pub heard_pos: f64,
    /// How late the output is in all, in frames (delay compensation, master, limiter).
    pub output_latency_frames: u32,
    /// A delay compensation was cut to its maximum.
    pub pdc_clamped: u8,
    pub _pad2: [u8; 3],
}

#[repr(C)]
pub struct SBTrackState {
    pub playing_slot: i32,
    pub queued_slot: i32,
    pub clip_tick: i32,
    pub follows_arr: u8,
    pub _pad: [u8; 3],
    pub peak_l: f32,
    pub peak_r: f32,
}

#[repr(C)]
pub struct SBDeviceInfo {
    pub name: *const c_char,
    pub is_instrument: u8,
    pub is_midi: u8,
    pub _pad: [u8; 2],
    pub param_count: u32,
    pub lane_count: u32,
}

#[repr(C)]
pub struct SBParamInfo {
    pub name: *const c_char,
    pub group: *const c_char,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub unit: u32,
    pub log: u8,
    pub _pad: [u8; 3],
    pub choice_count: u32,
}

unsafe fn eng<'a>(e: *mut SBEngine) -> Option<&'a mut SBEngine> {
    // SAFETY: the pointer comes from sb_engine_new and is used from one thread.
    unsafe { e.as_mut() }
}

unsafe fn send(e: *mut SBEngine, cmd: Cmd) -> bool {
    unsafe { eng(e) }.is_some_and(|e| e.host.ctl.send(cmd))
}

unsafe fn write_err(buf: *mut c_char, len: usize, msg: &str) {
    if buf.is_null() || len == 0 {
        return;
    }
    let bytes = msg.as_bytes();
    let n = bytes.len().min(len - 1);
    // SAFETY: caller provides `len` writable bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, n);
        *buf.add(n) = 0;
    }
}

// ---- lifecycle -------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_engine_new(buffer_frames: u32, err: *mut c_char, err_len: usize) -> *mut SBEngine {
    match AudioHost::open(buffer_frames) {
        Ok(host) => Box::into_raw(Box::new(SBEngine { host })),
        Err(msg) => {
            unsafe { write_err(err, err_len, &msg) };
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_engine_free(e: *mut SBEngine) {
    if !e.is_null() {
        // SAFETY: pointer from sb_engine_new, freed once.
        drop(unsafe { Box::from_raw(e) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sb_state_size() -> usize {
    size_of::<SBState>()
}

#[unsafe(no_mangle)]
pub extern "C" fn sb_track_state_size() -> usize {
    size_of::<SBTrackState>()
}

#[unsafe(no_mangle)]
pub extern "C" fn sb_device_info_size() -> usize {
    size_of::<SBDeviceInfo>()
}

#[unsafe(no_mangle)]
pub extern "C" fn sb_param_info_size() -> usize {
    size_of::<SBParamInfo>()
}

/// Sets the master limiter: lookahead in ms (1.5 to 6), release in ms, ceiling and input
/// gain in dB, and whether it limits the true peak (between samples) or the sample peak.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_limiter(e: *mut SBEngine, lookahead_ms: f32, release_ms: f32, ceiling_db: f32, gain_db: f32, true_peak: bool) {
    unsafe { send(e, Cmd::SetLimiter { lookahead_ms, release_ms, ceiling_db, gain_db, true_peak }) };
}

/// Starts the master input peak and limiter readings of [`SBState`] over.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_reset_master_stats(e: *mut SBEngine) {
    if let Some(e) = unsafe { eng(e) } {
        e.host.ctl.shared.reset_master_stats();
    }
}

/// Fills `out`. Also frees devices the engine handed back. Resets the CPU peak.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_engine_get_state(e: *mut SBEngine, out: *mut SBState) -> bool {
    let (Some(e), Some(out)) = (unsafe { eng(e) }, unsafe { out.as_mut() }) else { return false };
    e.host.ctl.collect();
    let s = &e.host.ctl.shared;
    *out = SBState {
        song_pos: e.host.ctl.song_pos(),
        cpu_load: f32::from_bits(s.load_last.load(Relaxed)),
        cpu_peak: f32::from_bits(s.load_peak.swap(0, Relaxed)),
        sample_rate: e.host.sample_rate,
        buffer_frames: s.frames_last.load(Relaxed),
        requested_frames: e.host.requested_frames,
        playing: s.playing.load(Relaxed) as u8,
        _pad: [0; 3],
        callbacks: s.callbacks.load(Relaxed),
        overruns: s.overruns.load(Relaxed),
        nonfinite: s.nonfinite.load(Relaxed),
        dropped_events: s.dropped_events.load(Relaxed),
        stream_misses: s.stream_misses.load(Relaxed),
        master_in_peak: f32::from_bits(s.master_in_peak.load(Relaxed)),
        limiter_min_gain: f32::from_bits(s.limiter_min_gain.load(Relaxed)),
        limited_frames: s.limited_frames.load(Relaxed),
        device_errors: s.device_errors.load(Relaxed),
        limiter_meter: f32::from_bits(s.limiter_meter.swap(1f32.to_bits(), Relaxed)),
        limiter_latency_frames: s.limiter_latency.load(Relaxed),
        limiter_safety: s.limiter_safety.load(Relaxed),
        heard_pos: f64::from_bits(s.heard_pos.load(Relaxed)),
        output_latency_frames: s.output_latency.load(Relaxed),
        pdc_clamped: s.pdc_clamped.load(Relaxed) as u8,
        _pad2: [0; 3],
    };
    true
}

/// Bus 0..15 are tracks, 16 is the master. Resets the peak meters.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_engine_get_track_state(e: *mut SBEngine, track: u32, out: *mut SBTrackState) -> bool {
    let (Some(e), Some(out)) = (unsafe { eng(e) }, unsafe { out.as_mut() }) else { return false };
    let Some(ts) = e.host.ctl.shared.tracks.get(track as usize) else { return false };
    *out = SBTrackState {
        playing_slot: ts.playing_slot.load(Relaxed),
        queued_slot: ts.queued.load(Relaxed),
        clip_tick: ts.clip_tick.load(Relaxed),
        follows_arr: ts.follows_arr.load(Relaxed) as u8,
        _pad: [0; 3],
        peak_l: f32::from_bits(ts.peak_l.swap(0, Relaxed)),
        peak_r: f32::from_bits(ts.peak_r.swap(0, Relaxed)),
    };
    true
}

// ---- transport and session ---------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_play(e: *mut SBEngine) -> bool {
    unsafe { send(e, Cmd::Play) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_stop(e: *mut SBEngine) -> bool {
    unsafe { send(e, Cmd::Stop) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_bpm(e: *mut SBEngine, bpm: f32) -> bool {
    unsafe { send(e, Cmd::SetBpm(bpm)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_quantization(e: *mut SBEngine, ticks: u32) -> bool {
    unsafe { send(e, Cmd::SetQuantization(ticks)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_nudge(e: *mut SBEngine, nudge: f32) -> bool {
    unsafe { send(e, Cmd::SetNudge(nudge)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_panic(e: *mut SBEngine) -> bool {
    unsafe { send(e, Cmd::Panic) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_freeze(e: *mut SBEngine, on: bool, bars: f32) -> bool {
    unsafe { send(e, Cmd::SetFreeze { on, bars }) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_follow_action(e: *mut SBEngine, track: u32, slot: u32, action: u32, after_ticks: u32) -> bool {
    let fa = match action {
        1 => crate::engine::FollowAction::Next,
        2 => crate::engine::FollowAction::Previous,
        3 => crate::engine::FollowAction::First,
        4 => crate::engine::FollowAction::Stop,
        5 => crate::engine::FollowAction::Any,
        6 => crate::engine::FollowAction::Again,
        _ => crate::engine::FollowAction::None,
    };
    unsafe { send(e, Cmd::SetFollowAction { track: track as u8, slot: slot as u16, action: fa, after_ticks }) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_locate(e: *mut SBEngine, tick: u32) -> bool {
    unsafe { send(e, Cmd::Locate(tick)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_loop(e: *mut SBEngine, on: bool, start: u32, end: u32) -> bool {
    unsafe { send(e, Cmd::SetLoop { on, start, end }) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_launch(e: *mut SBEngine, track: u32, slot: u32) -> bool {
    unsafe { send(e, Cmd::Launch { track: track.min(255) as u8, slot: slot.min(u16::MAX as u32) as u16 }) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_stop_track(e: *mut SBEngine, track: u32) -> bool {
    unsafe { send(e, Cmd::StopTrack(track.min(255) as u8)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_launch_scene(e: *mut SBEngine, scene: u32) -> bool {
    unsafe { send(e, Cmd::LaunchScene(scene.min(u16::MAX as u32) as u16)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_stop_all(e: *mut SBEngine) -> bool {
    unsafe { send(e, Cmd::StopAll) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_back_to_arrangement(e: *mut SBEngine) -> bool {
    unsafe { send(e, Cmd::BackToArrangement) }
}

// ---- clips and arrangement --------------------------------------------------------

/// Replaces the clip in a session slot. `notes` points to `count` notes (ticks, PPQ 960).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_clip_set(e: *mut SBEngine, track: u32, slot: u32, len_ticks: u32, notes: *const Note, count: u32) -> bool {
    let src: &[Note] = if notes.is_null() || count == 0 {
        &[]
    } else {
        // SAFETY: caller provides `count` notes.
        unsafe { std::slice::from_raw_parts(notes, count as usize) }
    };
    let clip = Clip::new(len_ticks, src);
    unsafe { send(e, Cmd::SetClip { track: track.min(255) as u8, slot: slot.min(u16::MAX as u32) as u16, clip }) }
}

/// Opaque handle to decoded audio at the engine sample rate.
pub struct SBSample(Arc<Sample>);

/// Copies `frames` frames of audio (`r` may be null for mono). Returns null if
/// `l` is null, `frames` is zero or the sample is longer than ten minutes at 192 kHz.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_sample_new(l: *const f32, r: *const f32, frames: u32) -> *mut SBSample {
    if l.is_null() || frames == 0 || frames > 192_000 * 600 {
        return std::ptr::null_mut();
    }
    // SAFETY: caller provides `frames` floats in each non-null buffer.
    let l = unsafe { std::slice::from_raw_parts(l, frames as usize) };
    let r = if r.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(r, frames as usize) }) };
    Box::into_raw(Box::new(SBSample(Sample::new(l, r))))
}

/// Releases the caller's handle. Clips that use the sample keep it alive.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_sample_free(s: *mut SBSample) {
    if !s.is_null() {
        // SAFETY: pointer from sb_sample_new, freed once.
        drop(unsafe { Box::from_raw(s) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_sample_frames(s: *const SBSample) -> u32 {
    unsafe { s.as_ref() }.map_or(0, |s| s.0.frames() as u32)
}

/// Replaces the clip in a slot with an audio clip playing `sample`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_clip_set_audio(
    e: *mut SBEngine,
    track: u32,
    slot: u32,
    len_ticks: u32,
    sample: *const SBSample,
    gain: f32,
    fit: bool,
    region: *const SBRegion,
) -> bool {
    let Some(s) = (unsafe { sample.as_ref() }) else { return false };
    let clip = unsafe { placed(Clip::audio(len_ticks, s.0.clone(), gain, fit), region) };
    unsafe { send(e, Cmd::SetClip { track: track.min(255) as u8, slot: slot.min(u16::MAX as u32) as u16, clip }) }
}

/// Where an audio clip plays in its file (see [`Region`]). `warp` holds `warp_count`
/// pairs (clip tick, seconds into the file); it may be null when `warp_count` is 0.
/// `slices` holds `slice_count` pairs the same way for beats mode (see [`Slices`]),
/// and `slice_loop` is 0 (off), 1 (forward) or 2 (back and forth). With `stretch` the
/// clip plays in Complex mode (see [`crate::stretch`]), time-stretched to its warp;
/// `attacks` holds `attack_count` seconds into the file where its phases start again.
#[repr(C)]
pub struct SBRegion {
    pub start: u32,
    pub loop_start: u32,
    pub one_shot: bool,
    pub warp: *const f64,
    pub warp_count: u32,
    pub slices: *const f64,
    pub slice_count: u32,
    pub slice_loop: u8,
    pub stretch: bool,
    pub attacks: *const f64,
    pub attack_count: u32,
}

/// `count` pairs from `p`, at most 2^16; none from a null pointer.
unsafe fn pairs(p: *const f64, count: u32) -> Vec<(f64, f64)> {
    if p.is_null() || count == 0 {
        return Vec::new();
    }
    let v = unsafe { std::slice::from_raw_parts(p, count.min(1 << 16) as usize * 2) };
    v.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).collect()
}

/// The clip with the region and slices of `r`. A null region is the default: from the
/// clip start, looping the whole clip, no slices.
unsafe fn placed(clip: Box<Clip>, r: *const SBRegion) -> Box<Clip> {
    let Some(r) = (unsafe { r.as_ref() }) else { return clip };
    let region = Region { start: r.start, loop_start: r.loop_start, one_shot: r.one_shot, warp: unsafe { pairs(r.warp, r.warp_count) } };
    let looping = match r.slice_loop {
        1 => SliceLoop::Forward,
        2 => SliceLoop::BackAndForth,
        _ => SliceLoop::Off,
    };
    let clip = clip.with_region(region).with_slices(Slices { at: unsafe { pairs(r.slices, r.slice_count) }, looping });
    if !r.stretch {
        return clip;
    }
    let attacks = if r.attacks.is_null() || r.attack_count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(r.attacks, r.attack_count.min(1 << 20) as usize) }
    };
    clip.with_stretch(attacks)
}

// ---- disk streaming ----------------------------------------------------------------

/// Opaque handle to a file played from disk: its length and rate, and the decoded head
/// the engine plays while the reader fills a window.
pub struct SBStreamSource(Arc<StreamSource>);

/// Registers a streamed file. `frames` and `rate` are the file's own; the head holds
/// `head_frames` frames starting at file frame `head_start` (`r` may be null for mono).
/// With `as_i16` the head is kept as 16-bit integers, exact for 16-bit files.
/// Returns null on a null `l`, a zero length or rate, or a head that does not fit the file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_stream_source_new(
    e: *mut SBEngine,
    frames: u64,
    rate: f64,
    head_start: u64,
    l: *const f32,
    r: *const f32,
    head_frames: u32,
    as_i16: bool,
) -> *mut SBStreamSource {
    let Some(e) = (unsafe { eng(e) }) else { return std::ptr::null_mut() };
    if l.is_null() || frames == 0 || rate.is_nan() || rate <= 0.0 || head_start.saturating_add(head_frames as u64) > frames {
        return std::ptr::null_mut();
    }
    // SAFETY: caller provides `head_frames` floats in each non-null buffer.
    let l = unsafe { std::slice::from_raw_parts(l, head_frames as usize) };
    let r = if r.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(r, head_frames as usize) }) };
    let src = StreamSource::new(frames, rate, head_start, l, r, as_i16);
    e.host.ctl.streamer.register(&src);
    Box::into_raw(Box::new(SBStreamSource(src)))
}

/// Releases the caller's handle. Clips that use the source keep it alive.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_stream_source_free(s: *mut SBStreamSource) {
    if !s.is_null() {
        // SAFETY: pointer from sb_stream_source_new, freed once.
        drop(unsafe { Box::from_raw(s) });
    }
}

/// The id requests carry for this source (never 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_stream_source_id(s: *const SBStreamSource) -> u64 {
    unsafe { s.as_ref() }.map_or(0, |s| s.0.id)
}

/// Bytes the head takes in memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_stream_source_head_bytes(s: *const SBStreamSource) -> u64 {
    unsafe { s.as_ref() }.map_or(0, |s| s.0.head_bytes() as u64)
}

/// Replaces the clip in a slot with an audio clip played from disk.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_clip_set_stream(
    e: *mut SBEngine,
    track: u32,
    slot: u32,
    len_ticks: u32,
    source: *const SBStreamSource,
    gain: f32,
    fit: bool,
    region: *const SBRegion,
) -> bool {
    let Some(s) = (unsafe { source.as_ref() }) else { return false };
    let clip = unsafe { placed(Clip::streamed(len_ticks, s.0.clone(), gain, fit), region) };
    unsafe { send(e, Cmd::SetClip { track: track.min(255) as u8, slot: slot.min(u16::MAX as u32) as u16, clip }) }
}

/// The reader's handle to the stream windows. It outlives nothing: free it before the
/// engine, after the reader thread has stopped.
pub struct SBStreamer(Arc<Streamer>);

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_streamer(e: *mut SBEngine) -> *mut SBStreamer {
    let Some(e) = (unsafe { eng(e) }) else { return std::ptr::null_mut() };
    Box::into_raw(Box::new(SBStreamer(e.host.ctl.streamer.clone())))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_streamer_free(s: *mut SBStreamer) {
    if !s.is_null() {
        // SAFETY: pointer from sb_streamer, freed once.
        drop(unsafe { Box::from_raw(s) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sb_stream_request_size() -> usize {
    std::mem::size_of::<Request>()
}

/// Frames a read between frames can reach on either side of the position: a stream
/// head must start this many frames before the first frame its clip plays.
#[unsafe(no_mangle)]
pub extern "C" fn sb_interp_reach() -> u32 {
    crate::interp::REACH as u32
}

/// File frames a clip in Complex mode reads before where it starts: a stream head must
/// hold them for a launch to play at once.
#[unsafe(no_mangle)]
pub extern "C" fn sb_stretch_reach() -> u32 {
    (crate::stretch::N / 2) as u32
}

/// Output frames over which one beats-mode slice hands over to the next.
#[unsafe(no_mangle)]
pub extern "C" fn sb_slice_fade_frames() -> f64 {
    crate::engine::SLICE_FADE
}

// ---- attacks (beats mode) ------------------------------------------------------------

/// Finds the attacks of a file fed in chunks (see [`crate::onsets`]).
pub enum SBOnsets {
    Feeding(crate::onsets::Onsets),
    Done(Vec<f64>),
}

#[unsafe(no_mangle)]
pub extern "C" fn sb_onsets_new(rate: f64) -> *mut SBOnsets {
    Box::into_raw(Box::new(SBOnsets::Feeding(crate::onsets::Onsets::new(rate))))
}

/// Feeds `n` frames; `r` null for a mono file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_onsets_push(o: *mut SBOnsets, l: *const f32, r: *const f32, n: u32) {
    let Some(SBOnsets::Feeding(d)) = (unsafe { o.as_mut() }) else { return };
    if l.is_null() || n == 0 {
        return;
    }
    let l = unsafe { std::slice::from_raw_parts(l, n as usize) };
    let r = if r.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(r, n as usize) } };
    d.push(l, r);
}

/// Ends the file: returns how many attacks were found, then readable with sb_onsets_get.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_onsets_finish(o: *mut SBOnsets) -> u32 {
    let Some(o) = (unsafe { o.as_mut() }) else { return 0 };
    if let SBOnsets::Feeding(d) = std::mem::replace(o, SBOnsets::Done(Vec::new())) {
        *o = SBOnsets::Done(d.finish());
    }
    match o {
        SBOnsets::Done(v) => v.len() as u32,
        SBOnsets::Feeding(_) => 0,
    }
}

/// Copies up to `cap` attack times (seconds from the file start) to `out`; returns how many.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_onsets_get(o: *const SBOnsets, out: *mut f64, cap: u32) -> u32 {
    let Some(SBOnsets::Done(v)) = (unsafe { o.as_ref() }) else { return 0 };
    if out.is_null() {
        return 0;
    }
    let n = v.len().min(cap as usize);
    unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), out, n) };
    n as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_onsets_free(o: *mut SBOnsets) {
    if !o.is_null() {
        // SAFETY: pointer from sb_onsets_new, freed once.
        drop(unsafe { Box::from_raw(o) });
    }
}

/// Most an attack is placed after it starts: a slice starts this long, plus its
/// crossfade, before the attack.
#[unsafe(no_mangle)]
pub extern "C" fn sb_onset_late_seconds() -> f64 {
    crate::onsets::LATE_S
}

/// Bytes of window memory, fixed at engine start.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_streamer_window_bytes(s: *const SBStreamer) -> u64 {
    unsafe { s.as_ref() }.map_or(0, |s| s.0.window_bytes() as u64)
}

/// The next read to do: `out.frames` frames of source `out.source` from file frame
/// `out.start`. False when every window is full enough (sleep a little, then ask again).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_streamer_next(s: *const SBStreamer, out: *mut Request) -> bool {
    let (Some(s), Some(out)) = (unsafe { s.as_ref() }, unsafe { out.as_mut() }) else { return false };
    match s.0.next_request() {
        Some(r) => {
            *out = r;
            true
        }
        None => false,
    }
}

/// Hands the decoded frames of a request to its window (`r` may be null for mono).
/// `frames` may be fewer than asked, at the end of a file. Returns false if the window
/// moved on meanwhile; the frames are then dropped.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_streamer_write(s: *const SBStreamer, req: *const Request, l: *const f32, r: *const f32, frames: u32) -> bool {
    let (Some(s), Some(req)) = (unsafe { s.as_ref() }, unsafe { req.as_ref() }) else { return false };
    if l.is_null() || frames == 0 || frames > req.frames {
        return false;
    }
    // SAFETY: caller provides `frames` floats in each non-null buffer.
    let l = unsafe { std::slice::from_raw_parts(l, frames as usize) };
    let r = if r.is_null() { l } else { unsafe { std::slice::from_raw_parts(r, frames as usize) } };
    s.0.write(req, l, r)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_clip_delete(e: *mut SBEngine, track: u32, slot: u32) -> bool {
    unsafe { send(e, Cmd::DeleteClip { track: track.min(255) as u8, slot: slot.min(u16::MAX as u32) as u16 }) }
}

/// MIDI channel 0..15 for the track's clips.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_midi_channel(e: *mut SBEngine, track: u32, channel: u32) -> bool {
    unsafe { send(e, Cmd::SetMidiChannel(track.min(255) as u8, channel.min(15) as u8)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_arr_clear(e: *mut SBEngine, track: u32) -> bool {
    unsafe { send(e, Cmd::ArrClear(track.min(255) as u8)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_arr_add(e: *mut SBEngine, track: u32, start: u32, len: u32, slot: u32) -> bool {
    unsafe { send(e, Cmd::ArrAdd { track: track.min(255) as u8, clip: ArrClip { start, len, slot: slot.min(u16::MAX as u32) as u16 } }) }
}

// ---- mixer ------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_volume(e: *mut SBEngine, bus: u32, gain: f32) -> bool {
    unsafe { send(e, Cmd::SetVolume(bus.min(255) as u8, gain)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_pan(e: *mut SBEngine, bus: u32, pan: f32) -> bool {
    unsafe { send(e, Cmd::SetPan(bus.min(255) as u8, pan)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_mute(e: *mut SBEngine, bus: u32, mute: bool) -> bool {
    unsafe { send(e, Cmd::SetMute(bus.min(255) as u8, mute)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_solo(e: *mut SBEngine, track: u32, solo: bool) -> bool {
    unsafe { send(e, Cmd::SetSolo(track.min(255) as u8, solo)) }
}

/// Post-fader send from track `track` to return `ret` (0-based), linear gain 0..1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_send(e: *mut SBEngine, track: u32, ret: u32, gain: f32) -> bool {
    unsafe { send(e, Cmd::SetSend { track: track.min(255) as u8, ret: ret.min(255) as u8, gain }) }
}

/// Switches a return between post-fader (false, default) and pre-fader (true) sends.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_return_pre_fader(e: *mut SBEngine, ret: u32, pre: bool) -> bool {
    unsafe { send(e, Cmd::SetReturnPreFader { ret: ret.min(255) as u8, pre }) }
}

/// Routes soloed tracks to outputs 3-4 (Solo-as-Cue) instead of muting other tracks on Main 1-2.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_cue_out(e: *mut SBEngine, on: bool) -> bool {
    unsafe { send(e, Cmd::SetCueOut(on)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_reset_track(e: *mut SBEngine, bus: u32) -> bool {
    unsafe { send(e, Cmd::ResetTrack(bus.min(255) as u8)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_reset_all(e: *mut SBEngine) -> bool {
    unsafe { send(e, Cmd::ResetAll) }
}

// ---- devices ----------------------------------------------------------------------

/// `kind` < 0 removes the instrument. The device is allocated here, on the calling thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_instrument(e: *mut SBEngine, track: u32, kind: i32) -> bool {
    let Some(en) = (unsafe { eng(e) }) else { return false };
    let dev = if kind < 0 {
        None
    } else {
        match DeviceKind::from_u32(kind as u32) {
            Some(k) if k.is_instrument() => Some(en.host.ctl.device(k)),
            _ => return false,
        }
    };
    en.host.ctl.send(Cmd::SetInstrument(track.min(255) as u8, dev))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_insert_fx(e: *mut SBEngine, bus: u32, index: u32, kind: u32) -> bool {
    let Some(en) = (unsafe { eng(e) }) else { return false };
    match DeviceKind::from_u32(kind) {
        Some(k) if !k.is_instrument() && !k.is_midi() && (bus as usize) < NUM_BUSES => {
            let dev = en.host.ctl.device(k);
            en.host.ctl.send(Cmd::InsertFx { track: bus as u8, index: index.min(255) as u8, dev })
        }
        _ => false,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_remove_fx(e: *mut SBEngine, bus: u32, index: u32) -> bool {
    unsafe { send(e, Cmd::RemoveFx { track: bus.min(255) as u8, index: index.min(255) as u8 }) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_move_fx(e: *mut SBEngine, bus: u32, from: u32, to: u32) -> bool {
    unsafe { send(e, Cmd::MoveFx { track: bus.min(255) as u8, from: from.min(255) as u8, to: to.min(255) as u8 }) }
}

/// A built-in MIDI effect, allocated here on the calling thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_insert_midi_fx(e: *mut SBEngine, track: u32, index: u32, kind: u32) -> bool {
    match DeviceKind::from_u32(kind) {
        Some(k) if k.is_midi() && (track as usize) < MAX_TRACKS => {
            let dev = MidiSlot::new(k);
            unsafe { send(e, Cmd::InsertMidiFx { track: track as u8, index: index.min(255) as u8, dev }) }
        }
        _ => false,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_remove_midi_fx(e: *mut SBEngine, track: u32, index: u32) -> bool {
    unsafe { send(e, Cmd::RemoveMidiFx { track: track.min(255) as u8, index: index.min(255) as u8 }) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_move_midi_fx(e: *mut SBEngine, track: u32, from: u32, to: u32) -> bool {
    unsafe { send(e, Cmd::MoveMidiFx { track: track.min(255) as u8, from: from.min(255) as u8, to: to.min(255) as u8 }) }
}

/// Lowest device slot: the last MIDI effect.
const MIN_SLOT: i32 = -1 - MAX_MIDI_FX as i32;

/// `slot` -1 is the instrument, 0.. the effects, -2 - i the MIDI effect i.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_device_on(e: *mut SBEngine, bus: u32, slot: i32, on: bool) -> bool {
    unsafe { send(e, Cmd::SetDeviceOn { track: bus.min(255) as u8, slot: slot.clamp(MIN_SLOT, 127) as i8, on }) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_param(e: *mut SBEngine, bus: u32, slot: i32, param: u32, value: f32) -> bool {
    let cmd = Cmd::SetParam { track: bus.min(255) as u8, slot: slot.clamp(MIN_SLOT, 127) as i8, param: param.min(u16::MAX as u32) as u16, value };
    unsafe { send(e, cmd) }
}

// ---- device catalog ---------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn sb_device_kind_count() -> u32 {
    DeviceKind::ALL.len() as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_device_kind_info(kind: u32, out: *mut SBDeviceInfo) -> bool {
    let (Some(k), Some(out)) = (DeviceKind::from_u32(kind), unsafe { out.as_mut() }) else { return false };
    *out = SBDeviceInfo {
        name: k.name().as_ptr(),
        is_instrument: k.is_instrument() as u8,
        is_midi: k.is_midi() as u8,
        _pad: [0; 2],
        param_count: k.params().len() as u32,
        lane_count: k.lanes().len() as u32,
    };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_param_info(kind: u32, index: u32, out: *mut SBParamInfo) -> bool {
    let Some(k) = DeviceKind::from_u32(kind) else { return false };
    let (Some(p), Some(out)) = (k.params().get(index as usize), unsafe { out.as_mut() }) else { return false };
    *out = SBParamInfo {
        name: p.name.as_ptr(),
        group: p.group.as_ptr(),
        min: p.min,
        max: p.max,
        def: p.default,
        unit: p.unit as u32,
        log: p.log as u8,
        _pad: [0; 3],
        choice_count: p.choices.len() as u32,
    };
    true
}

/// Static string, or NULL when out of range.
#[unsafe(no_mangle)]
pub extern "C" fn sb_param_choice(kind: u32, index: u32, choice: u32) -> *const c_char {
    DeviceKind::from_u32(kind)
        .and_then(|k| k.params().get(index as usize))
        .and_then(|p| p.choices.get(choice as usize))
        .map_or(std::ptr::null(), |c| c.as_ptr())
}

/// Static string, or NULL when out of range.
#[unsafe(no_mangle)]
pub extern "C" fn sb_lane_name(kind: u32, lane: u32) -> *const c_char {
    DeviceKind::from_u32(kind).and_then(|k| k.lanes().get(lane as usize)).map_or(std::ptr::null(), |c| c.0.as_ptr())
}

/// MIDI note of a lane, or -1 when out of range.
#[unsafe(no_mangle)]
pub extern "C" fn sb_lane_pitch(kind: u32, lane: u32) -> i32 {
    DeviceKind::from_u32(kind).and_then(|k| k.lanes().get(lane as usize)).map_or(-1, |c| c.1 as i32)
}

// ---- Audio Unit plugins ------------------------------------------------------------

#[cfg(target_os = "macos")]
fn open_plugin(
    e: &SBEngine,
    kind: u32,
    sub: u32,
    manu: u32,
    unit_out: *mut *mut std::ffi::c_void,
    err: *mut c_char,
    err_len: usize,
) -> Option<DeviceSlot> {
    use crate::devices::au::{AudioComponentDescription, AuPlugin};
    let desc = AudioComponentDescription { component_type: kind, sub_type: sub, manufacturer: manu, flags: 0, flags_mask: 0 };
    match AuPlugin::open(desc, e.host.ctl.sr) {
        Ok(p) => {
            if !unit_out.is_null() {
                // SAFETY: caller passes a writable pointer slot.
                unsafe { *unit_out = p.raw_unit() };
            }
            let inst = p.is_instrument();
            Some(DeviceSlot::plugin(Box::new(p), inst))
        }
        Err(msg) => {
            unsafe { write_err(err, err_len, &msg) };
            None
        }
    }
}

/// Loads an Audio Unit instrument (type 'aumu' or 'augn') on a track. On success writes
/// the AudioComponentInstance to `unit_out` so the UI can show the plugin's view.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_set_instrument_plugin(
    e: *mut SBEngine,
    track: u32,
    kind: u32,
    sub: u32,
    manu: u32,
    unit_out: *mut *mut std::ffi::c_void,
    err: *mut c_char,
    err_len: usize,
) -> bool {
    let Some(en) = (unsafe { eng(e) }) else { return false };
    let Some(slot) = open_plugin(en, kind, sub, manu, unit_out, err, err_len) else { return false };
    if !slot.is_instrument {
        unsafe { write_err(err, err_len, "not an instrument") };
        return false;
    }
    en.host.ctl.send(Cmd::SetInstrument(track.min(255) as u8, Some(slot)))
}

/// Inserts an Audio Unit effect (type 'aufx' or 'aumf') into a track or the master chain.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sb_insert_plugin(
    e: *mut SBEngine,
    bus: u32,
    index: u32,
    kind: u32,
    sub: u32,
    manu: u32,
    unit_out: *mut *mut std::ffi::c_void,
    err: *mut c_char,
    err_len: usize,
) -> bool {
    let Some(en) = (unsafe { eng(e) }) else { return false };
    let Some(slot) = open_plugin(en, kind, sub, manu, unit_out, err, err_len) else { return false };
    if slot.is_instrument {
        unsafe { write_err(err, err_len, "not an effect") };
        return false;
    }
    en.host.ctl.send(Cmd::InsertFx { track: bus.min(255) as u8, index: index.min(255) as u8, dev: slot })
}

/// Engine version string.
#[unsafe(no_mangle)]
pub extern "C" fn sb_version() -> *const c_char {
    c"0.1.0".as_ptr()
}
