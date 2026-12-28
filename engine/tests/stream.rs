//! Disk streaming: a streamed clip must sound exactly like the same audio held in
//! memory, and the head must hide the disk latency of a launch or a loop.
//!
//! The reader is simulated in virtual time: a request is served `open` seconds after
//! it was made when it starts somewhere new (a file open, a seek) and `chunk` seconds
//! after when it continues the previous read. One request is in flight at a time, as
//! with one reader thread.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use common::*;
use seqbeat_engine::{BAR_TICKS, Clip, Cmd, Controller, Engine, PPQ, Region, Request, Sample, StreamSource};

/// 16-bit values (multiples of 1/32768) up to about -8 dBFS, so the i16 head is exact
/// and the limiter stays out of the way.
fn signal(frames: usize, seed: u64) -> (Vec<f32>, Vec<f32>) {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        ((x >> 40) as i32 % 13_000) as f32 / 32768.0
    };
    let mut l = Vec::with_capacity(frames);
    let mut r = Vec::with_capacity(frames);
    for _ in 0..frames {
        l.push(next());
        r.push(next());
    }
    (l, r)
}

struct Reader {
    l: Arc<Vec<f32>>,
    r: Arc<Vec<f32>>,
    source: u64,
    open: f64,
    chunk: f64,
    now: f64,
    pending: Option<(Request, f64)>,
    last_end: Vec<(u32, u64)>,
    /// Frames delivered, and requests that started somewhere new.
    written: u64,
    jumps: u64,
    reads: u64,
}

impl Reader {
    /// Advances virtual time by `dt` seconds, serving and issuing requests.
    fn step(&mut self, c: &Controller, dt: f64) {
        self.now += dt;
        loop {
            if let Some((req, ready)) = self.pending {
                if ready > self.now {
                    return;
                }
                assert_eq!(req.source, self.source);
                let (a, b) = (req.start as usize, (req.start + req.frames as u64) as usize);
                if c.streamer.write(&req, &self.l[a..b], &self.r[a..b]) {
                    self.written += req.frames as u64;
                    self.reads += 1;
                }
                self.last_end.retain(|&(w, _)| w != req.window);
                self.last_end.push((req.window, req.start + req.frames as u64));
                self.pending = None;
            }
            let Some(req) = c.streamer.next_request() else { return };
            let continues = self.last_end.iter().any(|&(w, e)| w == req.window && e == req.start);
            self.jumps += u64::from(!continues);
            self.pending = Some((req, self.now + if continues { self.chunk } else { self.open }));
        }
    }
}

const RATE: f64 = 48_000.0;

/// Head as the app builds it: from the file start to 1.25 bars (at 120 BPM) or 1 s,
/// whichever is longer.
fn head_frames(bpm: f64) -> usize {
    ((1.25 * 4.0 * 60.0 / bpm).max(1.0) * RATE) as usize
}

fn streamed(l: &[f32], r: &[f32], head: usize) -> Arc<StreamSource> {
    StreamSource::new(l.len() as u64, RATE, 0, &l[..head], Some(&r[..head]), true)
}

/// Renders `secs` seconds in 256-frame blocks, stepping the reader before each block.
fn run(e: &mut Engine, c: &mut Controller, reader: Option<&mut Reader>, secs: f64, events: &[(f64, Cmd)]) -> Vec<f32> {
    let block = 256;
    let frames = (secs * SR as f64) as usize;
    let mut out = vec![0.0; frames * 2];
    let mut ev = events.iter();
    let mut next_ev = ev.next();
    let mut reader = reader;
    for (b, chunk) in out.chunks_mut(block * 2).enumerate() {
        let t = (b * block) as f64 / SR as f64;
        while let Some((at, _)) = next_ev {
            if *at > t {
                break;
            }
            let (_, cmd) = next_ev.take().unwrap();
            c.send(clone_cmd(cmd));
            next_ev = ev.next();
        }
        if let Some(r) = reader.as_deref_mut() {
            r.step(c, block as f64 / SR as f64);
        }
        e.process(chunk, 2);
    }
    out
}

fn clone_cmd(c: &Cmd) -> Cmd {
    match c {
        Cmd::Launch { track, slot } => Cmd::Launch { track: *track, slot: *slot },
        Cmd::StopTrack(t) => Cmd::StopTrack(*t),
        Cmd::Play => Cmd::Play,
        Cmd::Stop => Cmd::Stop,
        _ => panic!("event not used by these tests"),
    }
}

fn seconds() -> f64 {
    std::env::var("STREAM_TEST_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(120.0)
}

/// A 120 BPM session: the clip in slot 0 is shorter than each play segment, so it
/// loops back to the head; at 40% of the run the clip is relaunched, and at 70% the
/// track stops and starts again three seconds later.
fn scenario(total: f64) -> Vec<(f64, Cmd)> {
    vec![
        (0.0, Cmd::Launch { track: 0, slot: 0 }),
        (total * 0.4, Cmd::Launch { track: 0, slot: 0 }),
        (total * 0.7, Cmd::StopTrack(0)),
        (total * 0.7 + 3.0, Cmd::Launch { track: 0, slot: 0 }),
    ]
}

fn clip_len(frames: usize) -> u32 {
    // Ten seconds shorter than the sample, in whole bars (one bar = 2 s at 120 BPM).
    let bars = ((frames as f64 / RATE - 10.0) / 2.0).floor().max(1.0) as u32;
    bars * BAR_TICKS
}

#[test]
fn streamed_clip_sounds_exactly_like_the_same_audio_in_memory() {
    let total = seconds();
    let frames = ((total * 0.2).max(16.0) * RATE) as usize;
    let (l, r) = signal(frames, 1);
    let len = clip_len(frames);

    let (mut e1, mut c1) = setup();
    c1.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(len, Sample::new(&l, Some(&r)), 1.0, false) });
    let expect = run(&mut e1, &mut c1, None, total, &scenario(total));

    let (mut e2, mut c2) = setup();
    let src = streamed(&l, &r, head_frames(120.0));
    c2.streamer.register(&src);
    let id = src.id;
    c2.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::streamed(len, src, 1.0, false) });
    let mut rd = Reader { l: Arc::new(l), r: Arc::new(r), source: id, open: 0.020, chunk: 0.012, now: 0.0, pending: None, last_end: vec![], written: 0, jumps: 0, reads: 0 };
    let got = run(&mut e2, &mut c2, Some(&mut rd), total, &scenario(total));

    assert_eq!(c2.shared.stream_misses.load(Relaxed), 0, "frames missed");
    // Most of the audio came through the window, and the clip looped and relaunched.
    let played = (total * RATE) as u64;
    println!("written {} frames of {played} played in {} reads, {} jumps, clip {} s", rd.written, rd.reads, rd.jumps, len as f64 / 960.0 / 2.0);
    // A file on a network share pays for every read: windows are topped up in chunks,
    // not a callback's worth at a time.
    assert!(rd.written / rd.reads >= 8192, "{} frames per read on average", rd.written / rd.reads);
    assert!(rd.written > played / 2, "the window delivered only {} frames", rd.written);
    assert!(rd.jumps >= 4, "only {} jumps: the loop or the relaunch was not exercised", rd.jumps);
    assert!(expect.iter().any(|&x| x != 0.0), "the reference is silent");
    let diff = expect.iter().zip(got.iter()).position(|(a, b)| a.to_bits() != b.to_bits());
    assert_eq!(diff, None, "first differing sample (interleaved index)");
}

fn misses_with(open: f64, head: usize) -> u64 {
    let total = 60.0;
    let frames = (16.0 * RATE) as usize;
    let (l, r) = signal(frames, 2);
    let (mut e, mut c) = setup();
    let src = streamed(&l, &r, head);
    c.streamer.register(&src);
    let id = src.id;
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::streamed(clip_len(frames), src, 1.0, false) });
    let mut rd = Reader { l: Arc::new(l), r: Arc::new(r), source: id, open, chunk: 0.012, now: 0.0, pending: None, last_end: vec![], written: 0, jumps: 0, reads: 0 };
    run(&mut e, &mut c, Some(&mut rd), total, &scenario(total));
    c.shared.stream_misses.load(Relaxed)
}

#[test]
fn the_head_hides_an_800_ms_disk_delay_on_launch_loop_and_relaunch() {
    assert_eq!(misses_with(0.8, head_frames(120.0)), 0);
}

#[test]
fn a_delay_longer_than_the_head_is_heard_and_counted() {
    // 1.25 bars at 120 BPM is 2.5 s: a 3 s delay must leave a gap.
    assert!(misses_with(3.0, head_frames(120.0)) > 0);
}

#[test]
fn without_a_head_even_a_short_delay_is_heard() {
    assert!(misses_with(0.8, 2) > 0);
}

#[test]
fn a_16_bit_head_is_stored_exactly_in_half_the_memory() {
    let (l, r) = signal(48_000, 3);
    let a = StreamSource::new(96_000, RATE, 0, &l, Some(&r), true);
    let b = StreamSource::new(96_000, RATE, 0, &l, Some(&r), false);
    assert_eq!(a.head_bytes() * 2, b.head_bytes());
    for k in 0..48_000u64 {
        assert_eq!(a.head_frame(k), Some((l[k as usize], r[k as usize])));
    }
    assert_eq!(a.head_frame(48_000), None);
}

/// A region clip streamed with its head anchored where it plays first: from `start`
/// beats, looping back to `loop_start` beats, the file following warp markers a little
/// faster than its own speed. The head runs from the earlier of the two points (less the
/// frames the band-limited read reaches before it) to 1.25 bars past the later one. Returns (misses, first differing sample).
fn region_clip(start: u32, loop_start: u32) -> (u64, Option<usize>) {
    let total = 60.0;
    let frames = (40.0 * RATE) as usize;
    let (l, r) = signal(frames, 3);
    let warp = vec![(0.0, 0.0), (PPQ as f64, 0.48)];
    let region = Region { start: start * PPQ, loop_start: loop_start * PPQ, one_shot: false, warp };
    let len = (start.max(loop_start) + 16) * PPQ;
    let at = |beats: u32| (beats as f64 * 0.48 * RATE) as usize;

    let (mut e1, mut c1) = setup();
    let clip = Clip::audio(len, Sample::new(&l, Some(&r)), 1.0, false).with_region(region.clone());
    c1.send(Cmd::SetClip { track: 0, slot: 0, clip });
    let expect = run(&mut e1, &mut c1, None, total, &scenario(total));

    let (mut e2, mut c2) = setup();
    let (a, b) = (at(start.min(loop_start)) - seqbeat_engine::interp::REACH, at(start.max(loop_start)) + head_frames(120.0));
    let src = StreamSource::new(frames as u64, RATE, a as u64, &l[a..b], Some(&r[a..b]), true);
    c2.streamer.register(&src);
    let id = src.id;
    c2.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::streamed(len, src, 1.0, false).with_region(region) });
    let mut rd = Reader { l: Arc::new(l), r: Arc::new(r), source: id, open: 0.8, chunk: 0.012, now: 0.0, pending: None, last_end: vec![], written: 0, jumps: 0, reads: 0 };
    let got = run(&mut e2, &mut c2, Some(&mut rd), total, &scenario(total));
    assert!(expect.iter().any(|&x| x != 0.0), "the reference is silent");
    assert!(rd.jumps >= 4, "only {} jumps", rd.jumps);
    (c2.shared.stream_misses.load(Relaxed), expect.iter().zip(got.iter()).position(|(a, b)| a.to_bits() != b.to_bits()))
}

#[test]
fn a_region_clip_streams_exactly_like_memory_when_the_head_starts_at_its_launch_point() {
    assert_eq!(region_clip(8, 8), (0, None));
}

#[test]
fn a_head_that_spans_launch_and_loop_points_hides_the_disk_on_both() {
    assert_eq!(region_clip(12, 8), (0, None));
    assert_eq!(region_clip(8, 12), (0, None));
}

/// Plays a 40 s sample once through, with a 2-frame head and every seek taking `open`
/// seconds. Returns (missed frames, seconds of output that differ from memory after
/// `settle` seconds).
fn catch_up(open: f64, settle: f64) -> (u64, f64) {
    let total = 30.0;
    let frames = (40.0 * RATE) as usize;
    let (l, r) = signal(frames, 4);
    let len = 18 * BAR_TICKS;
    let events = [(0.0, Cmd::Launch { track: 0, slot: 0 })];

    let (mut e1, mut c1) = setup();
    c1.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(len, Sample::new(&l, Some(&r)), 1.0, false) });
    let expect = run(&mut e1, &mut c1, None, total, &events);

    let (mut e2, mut c2) = setup();
    let src = streamed(&l, &r, 2);
    c2.streamer.register(&src);
    let id = src.id;
    c2.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::streamed(len, src, 1.0, false) });
    let mut rd = Reader { l: Arc::new(l), r: Arc::new(r), source: id, open, chunk: 0.012, now: 0.0, pending: None, last_end: vec![], written: 0, jumps: 0, reads: 0 };
    let got = run(&mut e2, &mut c2, Some(&mut rd), total, &events);
    assert!(expect.iter().any(|&x| x != 0.0), "the reference is silent");
    let from = (settle * SR as f64) as usize * 2;
    let bad = expect[from..].iter().zip(&got[from..]).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
    println!("open {open} s: {} frames missed, {} reads, {} jumps, {bad} samples differ after {settle} s", c2.shared.stream_misses.load(Relaxed), rd.reads, rd.jumps);
    (c2.shared.stream_misses.load(Relaxed), bad as f64 / 2.0 / SR as f64)
}

#[test]
fn a_window_that_falls_behind_a_slow_disk_catches_up_and_then_plays_exactly() {
    // A seek slower than a chunk of playback (16384 frames, 0.34 s): the window must
    // start ahead of the play position, or it chases it for ever.
    for open in [0.5, 0.8, 1.5] {
        let (missed, differ) = catch_up(open, 4.0);
        assert!(missed > 0, "a {open} s seek with no head must be heard");
        assert_eq!(differ, 0.0, "a {open} s seek: still {differ} s wrong after 4 s");
    }
}

#[test]
fn a_loop_back_into_the_head_while_the_window_catches_up_starts_it_again_from_the_head() {
    // Launched at 10 s, outside the head (0 to 2.5 s): the window falls behind a 0.8 s
    // seek and restarts ahead. At 11 s the clip loops back to 0, inside the head, while
    // the window is still waiting for playback: it must refill from the head's end.
    let total = 30.0;
    let frames = (20.0 * RATE) as usize;
    let (l, r) = signal(frames, 5);
    let region = Region { start: 20 * PPQ, loop_start: 0, one_shot: false, warp: vec![] };
    let len = 22 * PPQ;
    let events = [(0.0, Cmd::Launch { track: 0, slot: 0 })];

    let (mut e1, mut c1) = setup();
    c1.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(len, Sample::new(&l, Some(&r)), 1.0, false).with_region(region.clone()) });
    let expect = run(&mut e1, &mut c1, None, total, &events);

    let (mut e2, mut c2) = setup();
    let src = streamed(&l, &r, head_frames(120.0));
    c2.streamer.register(&src);
    let id = src.id;
    c2.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::streamed(len, src, 1.0, false).with_region(region) });
    let mut rd = Reader { l: Arc::new(l), r: Arc::new(r), source: id, open: 0.8, chunk: 0.012, now: 0.0, pending: None, last_end: vec![], written: 0, jumps: 0, reads: 0 };
    let got = run(&mut e2, &mut c2, Some(&mut rd), total, &events);
    assert!(expect.iter().any(|&x| x != 0.0), "the reference is silent");
    // One second, the first loop back, reaches the output one limiter lookahead later.
    let from = (SR as usize + e2.latency_frames()) * 2;
    let bad = expect[from..].iter().zip(&got[from..]).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
    let missed = c2.shared.stream_misses.load(Relaxed);
    println!("{missed} frames missed, {} jumps, {bad} samples differ after the first loop", rd.jumps);
    assert!(missed > 0 && missed <= SR as u64, "{missed} frames missed");
    assert_eq!(bad, 0, "samples wrong after the loop back");
}
