//! Proves the audio callback never touches the allocator: a counting global allocator
//! is armed only while `Engine::process` runs, under a heavy and changing workload.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use seqbeat_engine::midi::{MAX_MIDI_FX, MidiSlot};
use seqbeat_engine::{ArrClip, BAR_TICKS, Clip, Cmd, DeviceKind, MASTER, MAX_SCENES, MAX_TRACKS, RETURN0, Region, STEP_TICKS, Sample, SliceLoop, Slices, StreamSource};

const MIDI_KINDS: [DeviceKind; 5] = [DeviceKind::Chord, DeviceKind::Arpeggiator, DeviceKind::Scale, DeviceKind::NoteLength, DeviceKind::Velocity];

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if ARMED.with(|a| a.get()) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if ARMED.with(|a| a.get()) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if ARMED.with(|a| a.get()) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// A plugin effect that delays by `n` frames and reports it, so delay compensation runs
/// with real delays on the tracks, the returns and the master.
struct Late {
    n: usize,
    l: Vec<f32>,
    pos: usize,
}

impl seqbeat_engine::device::Device for Late {
    fn process(&mut self, _: &[seqbeat_engine::device::MidiEvent], l: &mut [f32], r: &mut [f32], _: &seqbeat_engine::device::ProcessCtx) {
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            self.l[self.pos] = *a;
            self.pos = (self.pos + 1) % (self.n + 1);
            *a = self.l[self.pos];
            *b = *a;
        }
    }
    fn latency(&self) -> u32 {
        self.n as u32
    }
}

fn late(n: usize) -> seqbeat_engine::DeviceSlot {
    seqbeat_engine::DeviceSlot::plugin(Box::new(Late { n, l: vec![0.0; n + 1], pos: 0 }), false)
}

fn process_armed(e: &mut seqbeat_engine::Engine, buf: &mut [f32]) {
    ARMED.with(|a| a.set(true));
    e.process(buf, 2);
    ARMED.with(|a| a.set(false));
}

#[test]
fn audio_callback_never_allocates_or_frees() {
    let (mut e, mut c) = setup();
    let fx = [DeviceKind::Eq3, DeviceKind::Filter, DeviceKind::Drive, DeviceKind::Compressor, DeviceKind::Delay, DeviceKind::Reverb, DeviceKind::Crusher];
    let pitches: Vec<u8> = DeviceKind::DrumSynth.lanes().iter().map(|l| l.1).collect();
    let busy: Vec<(u8, u32)> = pitches.iter().enumerate().flat_map(|(i, &p)| (0..16u32).filter(move |s| (*s as usize + i).is_multiple_of(3)).map(move |s| (p, s))).collect();
    for t in 0..MAX_TRACKS as u8 {
        with_box(&mut c, t);
        for (i, k) in fx.iter().enumerate() {
            let d = c.device(*k);
            c.send(Cmd::InsertFx { track: t, index: i as u8, dev: d });
        }
        c.send(Cmd::SetClip { track: t, slot: 0, clip: clip_with(&busy, 16) });
        c.send(Cmd::SetClip { track: t, slot: 1, clip: clip_with(&busy[..10], 32) });
        c.send(Cmd::ArrAdd { track: t, clip: ArrClip { start: 0, len: 64 * STEP_TICKS, slot: 1 } });
        // A full chain of MIDI effects before the instrument, a different one per track.
        for i in 0..MAX_MIDI_FX {
            let kind = MIDI_KINDS[(t as usize + i) % MIDI_KINDS.len()];
            c.send(Cmd::InsertMidiFx { track: t, index: i as u8, dev: MidiSlot::new(kind) });
        }
    }
    // Audio clips: session slot 2 and an arrangement pool slot, sharing one sample that
    // the "UI" also keeps, so the engine only ever holds extra references to it.
    let noise: Vec<f32> = (0..48_000).map(|i| ((i * 7919) % 2000) as f32 / 1000.0 - 1.0).collect();
    let sample = Sample::new(&noise, None);
    let pool = MAX_SCENES as u16;
    // Odd tracks: a region with many warp markers, a loop point, and on every third
    // track a one-shot clip that stops its track in the middle of a callback.
    let region = |t: u8| Region {
        start: STEP_TICKS,
        loop_start: 2 * STEP_TICKS,
        one_shot: t.is_multiple_of(3),
        warp: (0..500).map(|i| (i as f64 * 30.0, i as f64 * 0.016)).collect(),
    };
    // Beats mode on odd tracks: slices slower than the file, so they run out of audio
    // and fade, loop forward or back and forth (by track) before the next one.
    let looping = |t: u8| [SliceLoop::Off, SliceLoop::Forward, SliceLoop::BackAndForth][t as usize % 3];
    let attacks: Vec<f64> = (0..300).map(|j| j as f64 * 0.021).collect();
    let slow = |t: u8| Slices { at: (0..200).map(|j| (j as f64 * 120.0, j as f64 * 0.03)).collect(), looping: looping(t) };
    for t in 0..MAX_TRACKS as u8 {
        let audio = Clip::audio(BAR_TICKS, sample.clone(), 0.5, t % 2 == 0);
        // Every fourth track plays in Complex mode instead: time-stretched, with attacks.
        let audio = match t % 4 {
            3 => audio.with_region(region(t)).with_stretch(&attacks),
            1 => audio.with_region(region(t)).with_slices(slow(t)),
            _ => audio,
        };
        c.send(Cmd::SetClip { track: t, slot: 2, clip: audio });
        c.send(Cmd::SetClip { track: t, slot: pool, clip: Clip::audio(BAR_TICKS / 2, sample.clone(), 0.5, false) });
        c.send(Cmd::ArrAdd { track: t, clip: ArrClip { start: 0, len: 64 * STEP_TICKS, slot: pool } });
    }
    // Streamed clips in session slot 3: a 10 s file with a 0.1 s head, so most of what plays comes from the windows, read by a "reader"
    // that runs between callbacks, unarmed, like the reader thread does.
    let long: Vec<f32> = (0..480_000).map(|i| ((i * 104_729) % 4000) as f32 / 2000.0 - 1.0).collect();
    let src = StreamSource::new(long.len() as u64, 48_000.0, 0, &long[..4_800], Some(&long[..4_800]), true);
    c.streamer.register(&src);
    // The region clips launch at file frame 6144 (tick 240 on the warp markers) and loop
    // back to 12288: their source's head spans both, with the frames the band-limited
    // read reaches before the first, as the app builds it.
    let (h0, h1) = (6_144 - seqbeat_engine::interp::REACH.max(seqbeat_engine::stretch::N / 2), 12_288 + 4_800);
    let src_region = StreamSource::new(long.len() as u64, 48_000.0, h0 as u64, &long[h0..h1], Some(&long[h0..h1]), true);
    c.streamer.register(&src_region);
    for t in 0..MAX_TRACKS as u8 {
        let streamed = if t % 4 == 3 {
            Clip::streamed(BAR_TICKS * 4, src_region.clone(), 0.5, false).with_region(region(t)).with_stretch(&attacks)
        } else if t % 2 == 1 {
            // Slices on the warp markers' own positions, so the head still covers the launch.
            let on_warp = Slices { at: (0..100).map(|j| (j as f64 * 120.0, j as f64 * 0.064)).collect(), looping: looping(t) };
            Clip::streamed(BAR_TICKS * 4, src_region.clone(), 0.5, false).with_region(region(t)).with_slices(on_warp)
        } else {
            Clip::streamed(BAR_TICKS * 4, src.clone(), 0.5, true)
        };
        c.send(Cmd::SetClip { track: t, slot: 3, clip: streamed });
    }
    let streamer = c.streamer.clone();
    let serve = || {
        for _ in 0..4 {
            let Some(req) = streamer.next_request() else { break };
            let (a, b) = (req.start as usize, req.start as usize + req.frames as usize);
            streamer.write(&req, &long[a..b], &long[a..b]);
        }
    };
    let d = c.device(DeviceKind::Reverb);
    c.send(Cmd::InsertFx { track: MASTER as u8, index: 0, dev: d });
    // Latent effects: tracks 5 and 9 differ, return 1 and the master add theirs.
    c.send(Cmd::InsertFx { track: 5, index: 0, dev: late(700) });
    c.send(Cmd::InsertFx { track: 9, index: 0, dev: late(90) });
    c.send(Cmd::InsertFx { track: MASTER as u8, index: 1, dev: late(40) });
    // Two returns with effects, every track sending to both, and a clip in scene 300.
    for (j, k) in [DeviceKind::Reverb, DeviceKind::Delay].into_iter().enumerate() {
        let d = c.device(k);
        c.send(Cmd::InsertFx { track: (RETURN0 + j) as u8, index: 0, dev: d });
    }
    c.send(Cmd::InsertFx { track: RETURN0 as u8 + 1, index: 1, dev: late(300) });
    for t in 0..MAX_TRACKS as u8 {
        c.send(Cmd::SetSend { track: t, ret: 0, gain: 0.3 });
        c.send(Cmd::SetSend { track: t, ret: 1, gain: 0.2 });
        c.send(Cmd::SetClip { track: t, slot: 300, clip: clip_with(&busy, 16) });
    }
    c.send(Cmd::Play);

    let mut buf = vec![0.0f32; 128 * 2];
    // Warm up unarmed (first-touch work in the test harness itself).
    e.process(&mut buf, 2);
    // Delay compensation runs with real delays: T 700, R 300 (tracks 5 and 9 differ).
    let p = e.pdc_plan();
    assert_eq!((p.tracks, p.returns, p.send[9], p.ret[0]), (700, 300, 610, 300));

    let mut played_300 = false;


    ALLOCS.store(0, Ordering::SeqCst);
    for i in 0..6000 {
        // Commands are built and queued unarmed, like the UI thread does; the engine
        // applies them inside the armed callback, including device removals.
        match i % 1500 {
            10 => {
                c.send(Cmd::LaunchScene(0));
            }
            20 => {
                c.send(Cmd::SetParam { track: 3, slot: 1, param: 1, value: 300.0 });
            }
            30 => {
                c.send(Cmd::RemoveFx { track: 2, index: 0 });
            }
            40 => {
                let d = c.device(DeviceKind::Delay);
                c.send(Cmd::InsertFx { track: 2, index: 3, dev: d });
            }
            50 => {
                c.send(Cmd::SetClip { track: 1, slot: 0, clip: clip_with(&busy[..20], 16) });
            }
            60 => {
                c.send(Cmd::SetBpm(173.0));
            }
            65 => {
                // A lookahead change resets the limiter; the others only retune it.
                let ms = [1.5, 6.0, 3.0][(i / 1500) % 3];
                c.send(Cmd::SetLimiter { lookahead_ms: ms, release_ms: 50.0, ceiling_db: -1.0, gain_db: 3.0, true_peak: true });
            }
            75 => {
                c.send(Cmd::SetLimiter { lookahead_ms: 3.0, release_ms: 300.0, ceiling_db: -0.3, gain_db: 0.0, true_peak: (i / 1500) % 2 == 0 });
            }
            70 => {
                c.send(Cmd::MoveFx { track: 4, from: 0, to: 5 });
            }
            80 => {
                let d = c.device(DeviceKind::DrumSynth);
                c.send(Cmd::SetInstrument(5, Some(d)));
            }
            90 => {
                c.send(Cmd::BackToArrangement);
            }
            100 => {
                c.send(Cmd::ResetTrack(6));
            }
            110 => {
                c.send(Cmd::DeleteClip { track: 7, slot: 0 });
            }
            120 => {
                c.send(Cmd::Stop);
            }
            130 => {
                c.send(Cmd::Play);
            }
            140 => {
                c.send(Cmd::LaunchScene(2));
            }
            200 => {
                // Replaces a playing audio clip: the old one goes back for freeing.
                c.send(Cmd::SetClip { track: 9, slot: 2, clip: Clip::audio(BAR_TICKS * 2, sample.clone(), 1.0, true) });
            }
            210 => {
                c.send(Cmd::DeleteClip { track: 10, slot: 2 });
            }
            220 => {
                c.send(Cmd::ResetTrack(11));
            }
            230 => {
                c.send(Cmd::BackToArrangement);
            }
            300 => {
                // Even cycles play the streamed clips of scene 3, odd ones scene 300.
                c.send(Cmd::LaunchScene(if i / 1500 % 2 == 0 { 3 } else { 300 }));
            }
            // MIDI effect edits: each one also releases the track's notes.
            400 => {
                c.send(Cmd::RemoveMidiFx { track: 12, index: 1 });
            }
            410 => {
                c.send(Cmd::InsertMidiFx { track: 12, index: 0, dev: MidiSlot::new(DeviceKind::Arpeggiator) });
            }
            420 => {
                c.send(Cmd::MoveMidiFx { track: 13, from: 0, to: 3 });
            }
            430 => {
                c.send(Cmd::SetDeviceOn { track: 14, slot: -3, on: i / 1500 % 2 == 1 });
                // Switching a latent effect moves every compensation delay.
                c.send(Cmd::SetDeviceOn { track: 5, slot: 0, on: i / 1500 % 2 == 1 });
            }
            440 => {
                // Arpeggiator rate on track 1's first effect (Arpeggiator), 1/32.
                c.send(Cmd::SetParam { track: 1, slot: -2, param: 1, value: 0.0 });
            }
            450 => {
                c.send(Cmd::Locate(BAR_TICKS * 3 + 17));
            }
            1300 => {
                c.send(Cmd::SetSend { track: 0, ret: 1, gain: 1.0 });
                c.send(Cmd::RemoveFx { track: RETURN0 as u8, index: 0 });
            }
            1400 => {
                let d = c.device(DeviceKind::Reverb);
                c.send(Cmd::InsertFx { track: RETURN0 as u8, index: 0, dev: d });
                c.send(Cmd::ResetTrack((RETURN0 + 1) as u8));
            }
            1200 => {
                // Launches wait for the bar (520 callbacks at 173 BPM), so scene 3 has
                // been playing for about two seconds here. Replaces a playing streamed clip and deletes another one.
                c.send(Cmd::SetClip { track: 9, slot: 3, clip: Clip::streamed(BAR_TICKS * 2, src_region.clone(), 1.0, false).with_region(region(1)) });
                c.send(Cmd::DeleteClip { track: 10, slot: 3 });
            }
            _ => {}
        }
        process_armed(&mut e, &mut buf);
        c.collect();
        serve();
        played_300 |= c.shared.tracks[2].playing_slot.load(Ordering::SeqCst) == 300;
    }
    assert!(played_300, "scene 300 never played");
    let misses = c.shared.stream_misses.load(Ordering::SeqCst);
    eprintln!("stream misses: {misses}");
    assert_eq!(misses, 0, "a streamed clip played silence");
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0, "audio callback touched the allocator");
}

/// The end of a one-shot clip stops its track (and sends all-notes-off to its
/// instrument) inside the callback, with no command sent and nothing allocated.
#[test]
fn a_one_shot_clip_ends_and_stops_its_track_without_allocating() {
    let (mut e, mut c) = setup();
    with_box(&mut c, 0);
    let v: Vec<f32> = (0..48_000).map(|i| ((i * 7919) % 2000) as f32 / 2000.0 - 0.5).collect();
    let warp = (0..500).map(|i| (i as f64 * 30.0, i as f64 * 0.016)).collect();
    let region = Region { start: STEP_TICKS, loop_start: 0, one_shot: true, warp };
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(4 * STEP_TICKS, Sample::new(&v, None), 1.0, false).with_region(region) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let mut buf = vec![0.0f32; 256];
    for _ in 0..4 {
        e.process(&mut buf, 2);
    }
    let slot = || c.shared.tracks[0].playing_slot.load(Ordering::SeqCst);
    assert_eq!(slot(), 0, "the clip did not start");
    let before = ALLOCS.load(Ordering::SeqCst);
    // Three steps at 120 BPM are 18000 frames; the four callbacks above played 512 of
    // them, so the end falls in callback ceil(17488 / 128) = 137.
    let mut callbacks = 0;
    while slot() == 0 && callbacks < 400 {
        process_armed(&mut e, &mut buf);
        callbacks += 1;
    }
    assert_eq!(slot(), -1, "the track still plays after {callbacks} callbacks");
    assert_eq!(callbacks, 137, "stopped after {callbacks} callbacks");
    assert_eq!(ALLOCS.load(Ordering::SeqCst), before, "the callback touched the allocator");
}
