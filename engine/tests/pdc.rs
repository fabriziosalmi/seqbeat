//! Plugin delay compensation: every path reaches the master at the same time.
//!
//! The test devices are exact: an instrument that answers a note-on with one sample,
//! `lat` frames late, and reports `lat`; an effect that delays by `n` frames and reports
//! `n`. With the default limiter (3 ms lookahead, sample peak) the output is 144 frames
//! late before any device latency. At 120 BPM and 48 kHz one frame is 0.04 ticks.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use common::*;
use seqbeat_engine::device::{Device, MidiEvent, ProcessCtx};
use seqbeat_engine::pdc::{DelayLine, PDC_MAX, Plan};
use seqbeat_engine::{BAR_TICKS, Cmd, Controller, DeviceSlot, Engine, MASTER, MAX_RETURNS, MAX_TRACKS, RETURN0};

const LIM: usize = 144;
const AMP: f32 = 0.25;

/// One sample of `AMP` per note-on, on the chosen channels, `lat` frames late.
struct Click {
    left: bool,
    right: bool,
    lat: Arc<AtomicU32>,
    now: u64,
    due: [u64; 32],
    count: usize,
}

impl Device for Click {
    fn process(&mut self, events: &[MidiEvent], l: &mut [f32], r: &mut [f32], _ctx: &ProcessCtx) {
        let lat = self.lat.load(Relaxed) as u64;
        for e in events.iter().filter(|e| e.is_note_on()) {
            if self.count < self.due.len() {
                self.due[self.count] = self.now + e.offset as u64 + lat;
                self.count += 1;
            }
        }
        for i in 0..l.len() {
            let at = self.now + i as u64;
            if self.due[..self.count].contains(&at) {
                if self.left {
                    l[i] += AMP;
                }
                if self.right {
                    r[i] += AMP;
                }
            }
        }
        self.now += l.len() as u64;
        let end = self.now;
        let mut k = 0;
        for j in 0..self.count {
            if self.due[j] >= end {
                self.due[k] = self.due[j];
                k += 1;
            }
        }
        self.count = k;
    }
    fn latency(&self) -> u32 {
        self.lat.load(Relaxed)
    }
}

/// Delays both channels by exactly `n` frames.
struct Late {
    n: usize,
    l: Vec<f32>,
    r: Vec<f32>,
    pos: usize,
}

impl Late {
    fn slot(n: usize) -> DeviceSlot {
        DeviceSlot::plugin(Box::new(Late { n, l: vec![0.0; n + 1], r: vec![0.0; n + 1], pos: 0 }), false)
    }
}

impl Device for Late {
    fn process(&mut self, _: &[MidiEvent], l: &mut [f32], r: &mut [f32], _ctx: &ProcessCtx) {
        let cap = self.n + 1;
        for (a, b) in l.iter_mut().zip(r.iter_mut()) {
            self.l[self.pos] = *a;
            self.r[self.pos] = *b;
            let at = (self.pos + cap - self.n) % cap;
            *a = self.l[at];
            *b = self.r[at];
            self.pos = (self.pos + 1) % cap;
        }
    }
    fn latency(&self) -> u32 {
        self.n as u32
    }
}

/// Moves the left channel to the right, so a return's output can be told from the
/// direct path in the same render.
struct Swap;

impl Device for Swap {
    fn process(&mut self, _: &[MidiEvent], l: &mut [f32], r: &mut [f32], _ctx: &ProcessCtx) {
        r.copy_from_slice(l);
        l.fill(0.0);
    }
}

fn swap() -> DeviceSlot {
    DeviceSlot::plugin(Box::new(Swap), false)
}

/// A click instrument on `track`, with a latency the test can change, playing one bar
/// with hits at `steps`.
fn click(c: &mut Controller, track: u8, left: bool, right: bool, lat: u32, steps: &[u32]) -> Arc<AtomicU32> {
    let lat = Arc::new(AtomicU32::new(lat));
    let dev = Click { left, right, lat: lat.clone(), now: 0, due: [0; 32], count: 0 };
    c.send(Cmd::SetInstrument(track, Some(DeviceSlot::plugin(Box::new(dev), true))));
    let hits: Vec<(u8, u32)> = steps.iter().map(|&s| (KICK, s)).collect();
    c.send(Cmd::SetClip { track, slot: 0, clip: clip_with(&hits, 16) });
    lat
}

fn launch(c: &mut Controller, tracks: &[u8]) {
    for &t in tracks {
        c.send(Cmd::Launch { track: t, slot: 0 });
    }
}

/// Frames where the channel (0 left, 1 right) is not zero, counted from `base`.
fn hits(out: &[f32], ch: usize, base: usize) -> Vec<usize> {
    out.chunks(2).enumerate().filter(|(_, f)| f[ch] != 0.0).map(|(i, _)| base + i).collect()
}

fn fresh() -> (Engine, Controller) {
    let (e, c) = setup();
    assert_eq!(e.latency_frames(), LIM, "the default limiter is 3 ms, sample peak");
    (e, c)
}

#[test]
fn tracks_with_different_latencies_line_up() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 100, &[0]);
    click(&mut c, 1, false, true, 0, &[0]);
    launch(&mut c, &[0, 1]);
    let out = render_raw(&mut e, 2000, 256);
    // Prediction: T = 100, so track 1 is delayed by 100 and both reach the output at
    // 100 + 144 = 244. Without compensation the right would come at 144.
    assert_eq!(e.latency_frames(), 244);
    assert_eq!(hits(&out, 0, 0), vec![244]);
    assert_eq!(hits(&out, 1, 0), vec![244]);
}

#[test]
fn a_return_with_latency_meets_the_direct_path() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 0, &[0]);
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 1.0 });
    c.send(Cmd::InsertFx { track: RETURN0 as u8, index: 0, dev: Late::slot(300) });
    c.send(Cmd::InsertFx { track: RETURN0 as u8, index: 1, dev: swap() });
    launch(&mut c, &[0]);
    let out = render_raw(&mut e, 2000, 256);
    // Prediction: R = 300; the direct path (left) is delayed by 300, the return (right)
    // by 0: both at 300 + 144 = 444. Without the extra R the left would come at 144.
    assert_eq!(e.latency_frames(), 444);
    assert_eq!(hits(&out, 0, 0), vec![444]);
    assert_eq!(hits(&out, 1, 0), vec![444]);
}

#[test]
fn returns_with_different_latencies_line_up() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 0, &[0]);
    for j in 0..2 {
        c.send(Cmd::SetSend { track: 0, ret: j, gain: 1.0 });
    }
    c.send(Cmd::InsertFx { track: RETURN0 as u8, index: 0, dev: Late::slot(300) });
    c.send(Cmd::InsertFx { track: RETURN0 as u8, index: 1, dev: swap() });
    c.send(Cmd::InsertFx { track: RETURN0 as u8 + 1, index: 0, dev: swap() });
    launch(&mut c, &[0]);
    let out = render_raw(&mut e, 2000, 256);
    // Prediction: R = 300; return 1 is delayed by 300 to meet return 0, so both are one
    // right sample at 444, with the direct path on the left. Without the return delay
    // return 1 would come at 144.
    let p = e.pdc_plan();
    assert_eq!(&p.ret[..2], &[0, 300]);
    assert_eq!(hits(&out, 0, 0), vec![444]);
    assert_eq!(hits(&out, 1, 0), vec![444]);
}

#[test]
fn sends_from_tracks_with_different_latencies_reach_a_return_together() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 100, &[0]);
    click(&mut c, 1, true, false, 0, &[0]);
    for t in 0..2 {
        c.send(Cmd::SetSend { track: t, ret: 0, gain: 1.0 });
    }
    c.send(Cmd::InsertFx { track: RETURN0 as u8, index: 0, dev: swap() });
    launch(&mut c, &[0, 1]);
    let out = render_raw(&mut e, 2000, 256);
    // Prediction: T = 100, R = 0. Both direct paths sum into one left sample at 244 and
    // both sends into one right sample at 244. If the sends left before the track delay,
    // track 1's would reach the return 100 early: right at 144 and 244.
    assert_eq!(hits(&out, 0, 0), vec![244]);
    assert_eq!(hits(&out, 1, 0), vec![244]);
}

#[test]
fn total_latency_adds_tracks_returns_master_and_limiter() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 100, &[0]);
    c.send(Cmd::InsertFx { track: RETURN0 as u8 + 2, index: 0, dev: Late::slot(50) });
    c.send(Cmd::InsertFx { track: MASTER as u8, index: 0, dev: Late::slot(30) });
    launch(&mut c, &[0]);
    let out = render_raw(&mut e, 2000, 256);
    // Prediction: 100 + 50 + 30 + 144 = 324, and the click is heard exactly then.
    assert_eq!(e.latency_frames(), 324);
    assert_eq!(e.shared().output_latency.load(Relaxed), 324);
    assert_eq!(hits(&out, 0, 0), vec![324]);
    let p = e.pdc_plan();
    assert_eq!((p.tracks, p.returns, p.clamped), (100, 50, false));
    // True Peak adds its detector's 33 frames: 357.
    c.send(Cmd::SetLimiter { lookahead_ms: 3.0, release_ms: 100.0, ceiling_db: -0.3, gain_db: 0.0, true_peak: true });
    render_raw(&mut e, 256, 256);
    assert_eq!(e.latency_frames(), 357);
    assert_eq!(e.shared().output_latency.load(Relaxed), 357);
}

#[test]
fn a_switched_off_device_adds_no_latency() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 100, &[0]);
    c.send(Cmd::InsertFx { track: 1, index: 0, dev: Late::slot(70) });
    render_raw(&mut e, 256, 256);
    assert_eq!(e.latency_frames(), 244);
    c.send(Cmd::SetDeviceOn { track: 0, slot: -1, on: false });
    render_raw(&mut e, 256, 256);
    // Prediction: only track 1's delay is left: 70 + 144.
    assert_eq!(e.latency_frames(), 214);
    c.send(Cmd::SetDeviceOn { track: 1, slot: 0, on: false });
    render_raw(&mut e, 256, 256);
    assert_eq!(e.latency_frames(), LIM);
}

#[test]
fn a_latency_change_while_playing_realigns_the_tracks() {
    let (mut e, mut c) = fresh();
    // Hits every quarter: song frames 0, 24000, 48000, 72000.
    let lat = click(&mut c, 0, true, false, 0, &[0, 4, 8, 12]);
    click(&mut c, 1, false, true, 0, &[0, 4, 8, 12]);
    launch(&mut c, &[0, 1]);
    let a = render_raw(&mut e, 30_000, 256);
    assert_eq!(hits(&a, 0, 0), vec![144, 24_144]);
    assert_eq!(hits(&a, 1, 0), vec![144, 24_144]);
    lat.store(200, Relaxed);
    let b = render_raw(&mut e, 66_000, 256);
    // Prediction: from the next run track 1 is delayed by 200 and both meet at song
    // frame + 344. The 200 frames track 1 replays at the jump are silent here.
    assert_eq!(e.latency_frames(), 344);
    assert_eq!(hits(&b, 0, 30_000), vec![48_344, 72_344]);
    assert_eq!(hits(&b, 1, 30_000), vec![48_344, 72_344]);
}

#[test]
fn a_latency_over_the_cap_is_cut_and_flagged() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 20_000, &[0]);
    click(&mut c, 1, false, true, 0, &[0]);
    launch(&mut c, &[0, 1]);
    let out = render_raw(&mut e, 22_000, 256);
    // Prediction: track 1 would need 20000 but gets PDC_MAX = 16384, so it comes at
    // 16384 + 144 = 16528 and track 0 at 20144; the flag is up.
    let p = e.pdc_plan();
    assert!(p.clamped);
    assert_eq!((p.send[1], p.direct[1]), (PDC_MAX as u32, PDC_MAX as u32));
    assert!(e.shared().pdc_clamped.load(Relaxed));
    assert_eq!(hits(&out, 0, 0), vec![20_144]);
    assert_eq!(hits(&out, 1, 0), vec![16_528]);
    c.send(Cmd::SetDeviceOn { track: 0, slot: -1, on: false });
    render_raw(&mut e, 256, 256);
    assert!(!e.shared().pdc_clamped.load(Relaxed));
}

#[test]
fn the_heard_position_trails_the_song_by_the_output_latency() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 100, &[0]);
    render_raw(&mut e, 256, 256);
    // Stopped: the song position itself.
    assert_eq!(e.heard_pos(), 0.0);
    c.send(Cmd::SetLoop { on: true, start: 0, end: BAR_TICKS });
    c.send(Cmd::Play);
    render_raw(&mut e, 100, 100);
    // Prediction: 100 frames in, nothing played yet is heard: held at the start.
    assert_eq!(e.heard_pos(), 0.0);
    render_raw(&mut e, 900, 100);
    // 1000 frames in: (1000 - 244) * 0.04 = 30.24.
    assert!((e.heard_pos() - 30.24).abs() < 1e-9, "{}", e.heard_pos());
    assert_eq!(f64::from_bits(e.shared().heard_pos.load(Relaxed)), e.heard_pos());
    // The bar is 96000 frames; 100 frames past the wrap the song is at 4 ticks and
    // what is heard is still the end of the bar: 3840 + 4 - 9.76 = 3834.24.
    render_raw(&mut e, 95_100, 100);
    assert!((f64::from_bits(e.shared().song_pos.load(Relaxed)) - 4.0).abs() < 1e-9, "{}", f64::from_bits(e.shared().song_pos.load(Relaxed)));
    assert!((e.heard_pos() - 3834.24).abs() < 1e-9, "{}", e.heard_pos());
    // A jump while playing: held at the new place, then trailing it again.
    c.send(Cmd::Locate(1920));
    render_raw(&mut e, 100, 100);
    assert_eq!(e.heard_pos(), 1920.0);
    render_raw(&mut e, 900, 100);
    assert!((e.heard_pos() - 1950.24).abs() < 1e-9, "{}", e.heard_pos());
}

#[test]
fn a_delay_line_read_at_zero_is_the_block_itself_and_at_d_is_d_frames_back() {
    let mut line = DelayLine::new();
    let mut all_l: Vec<f32> = Vec::new();
    let mut all_r: Vec<f32> = Vec::new();
    let mut seed = 12_345u32;
    let mut rand = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed
    };
    let ds = [0usize, 1, 255, 256, 257, 4_099, PDC_MAX - 1, PDC_MAX];
    // Enough blocks to wrap the ring several times, with odd sizes.
    for _ in 0..1000 {
        let n = 1 + (rand() % 256) as usize;
        let l: Vec<f32> = (0..n).map(|_| rand() as f32 / u32::MAX as f32 - 0.5).collect();
        let r: Vec<f32> = (0..n).map(|_| rand() as f32 / u32::MAX as f32 - 0.5).collect();
        line.write(&l, &r);
        all_l.extend_from_slice(&l);
        all_r.extend_from_slice(&r);
        let total = all_l.len();
        for &d in &ds {
            let (mut gl, mut gr) = (vec![9.0f32; n], vec![9.0f32; n]);
            line.read(d, &mut gl, &mut gr);
            for i in 0..n {
                let at = (total - n + i) as isize - d as isize;
                let (wl, wr) = if at < 0 { (0.0, 0.0) } else { (all_l[at as usize], all_r[at as usize]) };
                assert_eq!((gl[i].to_bits(), gr[i].to_bits()), (wl.to_bits(), wr.to_bits()), "d {d} i {i} total {total}");
            }
        }
        // Over the cap reads as the cap.
        let (mut a, mut b) = (vec![0.0f32; n], vec![0.0f32; n]);
        let (mut a2, mut b2) = (vec![0.0f32; n], vec![0.0f32; n]);
        line.read(PDC_MAX + 500, &mut a, &mut b);
        line.read(PDC_MAX, &mut a2, &mut b2);
        assert_eq!((a, b), (a2, b2));
    }
}

#[test]
fn the_plan_delays_each_path_by_what_it_lacks() {
    let mut lt = [0u32; MAX_TRACKS];
    let mut lr = [0u32; MAX_RETURNS];
    lt[0] = 100;
    lt[2] = 50;
    lr[1] = 30;
    let p = Plan::new(&lt, &lr);
    assert_eq!((p.tracks, p.returns, p.clamped), (100, 30, false));
    assert_eq!(&p.send[..3], &[0, 100, 50]);
    assert_eq!(&p.direct[..3], &[30, 130, 80]);
    assert_eq!(&p.ret[..3], &[30, 0, 30]);
    // Nothing latent: every delay is 0, so every path is passed through bit for bit.
    let z = Plan::new(&[0; MAX_TRACKS], &[0; MAX_RETURNS]);
    assert_eq!(z, Plan::default());
    // A return over the cap.
    lr[1] = 20_000;
    let q = Plan::new(&lt, &lr);
    assert!(q.clamped);
    assert_eq!(q.ret[0], PDC_MAX as u32);
    assert_eq!(q.direct[1], PDC_MAX as u32);
}

#[test]
fn a_track_with_the_limiter_effect_stays_with_the_others() {
    let (mut e, mut c) = fresh();
    click(&mut c, 0, true, false, 0, &[0]);
    click(&mut c, 1, false, true, 0, &[0]);
    let d = c.device(seqbeat_engine::DeviceKind::Limiter);
    c.send(Cmd::InsertFx { track: 0, index: 0, dev: d });
    launch(&mut c, &[0, 1]);
    let out = render_raw(&mut e, 2000, 256);
    // Prediction: the effect's default is 3 ms True Peak, 177 frames; the click is under
    // its ceiling so it passes unchanged; both tracks come out at 177 + 144 = 321.
    assert_eq!(e.latency_frames(), 321);
    assert_eq!(hits(&out, 0, 0), vec![321]);
    assert_eq!(hits(&out, 1, 0), vec![321]);
}

#[test]
fn plan_accumulates_forward_return_chain_latencies() {
    let mut lt = [0u32; MAX_TRACKS];
    lt[0] = 100;
    let mut lr = [0u32; MAX_RETURNS];
    lr[0] = 200;
    lr[1] = 300;
    let mut edges = [[false; MAX_RETURNS]; MAX_RETURNS];
    edges[0][1] = true;
    let p = Plan::new_with_chains(&lt, &lr, &edges);
    assert_eq!(p.tracks, 100);
    assert_eq!(p.ret_in[0], 0);
    assert_eq!(p.ret_in[1], 200);
    assert_eq!(p.returns, 500);
    assert_eq!(p.ret[0], 300);
    assert_eq!(p.ret[1], 0);
    assert_eq!(p.direct[0], 500);
    assert_eq!(p.direct[1], 600);
}
