mod common;

use common::*;
use seqbeat_engine::{ArrClip, Cmd, DeviceKind, LIMIT, MASTER, MAX_SLOTS, MAX_TRACKS, STEP_TICKS, create};
use seqbeat_engine::device::{Device, MidiEvent, ProcessCtx};

#[test]
fn step_fires_on_the_exact_sample() {
    let (mut e, mut c) = setup();
    with_box(&mut c, 0);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: clip_with(&[(KICK, 4)], 16) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    // Odd host block size so step boundaries fall inside blocks.
    let out = render(&mut e, SPS * 6, 117);
    assert_eq!(first_nonzero_frame(&out), Some(4 * SPS));
}

#[test]
fn launch_while_playing_waits_for_the_next_bar() {
    let (mut e, mut c) = setup();
    with_box(&mut c, 0);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: clip_with(&[], 16) });
    c.send(Cmd::SetClip { track: 0, slot: 1, clip: clip_with(&[(KICK, 0)], 16) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let first = render(&mut e, 1000, 128);
    assert_eq!(first_nonzero_frame(&first), None);
    c.send(Cmd::Launch { track: 0, slot: 1 });
    let rest = render(&mut e, 16 * SPS + 2000, 128);
    // Bar 2 starts at frame 16 * SPS; `rest` began at frame 1000.
    let started = 1000;
    assert_eq!(first_nonzero_frame(&rest).map(|f| f + started), Some(16 * SPS));
}

#[test]
fn arrangement_plays_its_clips_at_their_position() {
    let (mut e, mut c) = setup();
    with_box(&mut c, 0);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: clip_with(&[(KICK, 0)], 16) });
    c.send(Cmd::ArrAdd { track: 0, clip: ArrClip { start: 32 * STEP_TICKS, len: 16 * STEP_TICKS, slot: 0 } });
    c.send(Cmd::Play);
    let out = render(&mut e, 40 * SPS, 256);
    assert_eq!(first_nonzero_frame(&out), Some(32 * SPS));
}

#[test]
fn session_clip_overrides_arrangement_until_back_to_arrangement() {
    let (mut e, mut c) = setup();
    with_box(&mut c, 0);
    // Slot 0: arrangement material (kick on every step). Slot 1: empty pattern.
    let all: Vec<(u8, u32)> = (0..16).map(|s| (KICK, s)).collect();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: clip_with(&all, 16) });
    c.send(Cmd::SetClip { track: 0, slot: 1, clip: clip_with(&[], 16) });
    c.send(Cmd::ArrAdd { track: 0, clip: ArrClip { start: 0, len: 1024 * STEP_TICKS, slot: 0 } });
    c.send(Cmd::Launch { track: 0, slot: 1 });
    let out = render(&mut e, 32 * SPS, 256);
    assert_eq!(first_nonzero_frame(&out), None, "session clip must silence the arrangement");
    c.send(Cmd::BackToArrangement);
    let out = render(&mut e, 2 * SPS, 256);
    assert!(first_nonzero_frame(&out).is_some(), "arrangement must resume");
}

#[test]
fn second_stop_returns_to_start_and_locate_moves_the_song() {
    let (mut e, mut c) = setup();
    c.send(Cmd::Locate(40 * STEP_TICKS));
    c.send(Cmd::Play);
    render_raw(&mut e, SPS * 2, 128);
    assert!((c.song_pos() - 42.0 * 240.0).abs() < 0.01, "pos {}", c.song_pos());
    c.send(Cmd::Stop);
    render_raw(&mut e, 128, 128);
    assert!((c.song_pos() - 42.0 * 240.0).abs() < 0.01);
    c.send(Cmd::Stop);
    render_raw(&mut e, 128, 128);
    assert_eq!(c.song_pos(), 0.0);
}

#[test]
fn loop_wraps_the_song_position() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetLoop { on: true, start: 16 * STEP_TICKS, end: 32 * STEP_TICKS });
    c.send(Cmd::Locate(16 * STEP_TICKS));
    c.send(Cmd::Play);
    render_raw(&mut e, SPS * 20, 128);
    // 20 steps from 16 inside a 16-step loop lands on 16 + 4.
    assert!((c.song_pos() - 20.0 * 240.0).abs() < 0.01, "pos {}", c.song_pos());
}

#[test]
fn master_limiter_holds_the_ceiling_under_overload() {
    let (mut e, mut c) = setup();
    let mut busy = Vec::new();
    for &(_, pitch) in DeviceKind::DrumSynth.lanes() {
        for step in 0..16 {
            busy.push((pitch, step));
        }
    }
    for t in 0..MAX_TRACKS as u8 {
        with_box(&mut c, t);
        c.send(Cmd::SetVolume(t, 4.0));
        c.send(Cmd::SetClip { track: t, slot: 0, clip: clip_with(&busy, 16) });
    }
    c.send(Cmd::SetVolume(MASTER as u8, 4.0));
    c.send(Cmd::LaunchScene(0));
    let out = render(&mut e, 48_000 * 4, 256);
    let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
    assert!(peak <= LIMIT + 1e-6, "peak {peak}");
    assert!(peak > 0.5, "should be loud, got {peak}");
}

#[test]
fn every_device_stays_finite_at_parameter_extremes() {
    let mut rng = 0x1234_5678u32;
    let mut rand = move || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng >> 8) as f32 / 16_777_216.0
    };
    // Audio devices; the MIDI effects have their own test in tests/midi_fx.rs.
    for kind in DeviceKind::ALL.into_iter().filter(|k| !k.is_midi()) {
        for round in 0..24 {
            let mut d = seqbeat_engine::DeviceSlot::new(kind, 48_000.0);
            for (i, p) in kind.params().iter().enumerate() {
                let v = match round % 3 {
                    0 => p.min,
                    1 => p.max,
                    _ => p.min + (p.max - p.min) * rand(),
                };
                d.set_param(i, v);
            }
            let hits: Vec<MidiEvent> =
                (36..50).map(|p| MidiEvent { offset: (p as u32 - 36) * 3, status: 0x90, d1: p, d2: 127 }).collect();
            let mut ctx = ProcessCtx::stopped(48_000.0, 20.0 + 380.0 * rand());
            ctx.playing = true;
            let mut first = true;
            let mut l = vec![0.0f32; 256];
            let mut r = vec![0.0f32; 256];
            // EQ Eight stacks up to eight bands of up to +30 dB (or a Q 18 resonance) on one
            // frequency, and Multiband Dynamics its input, band output and global output
            // gains (+24 dB each) and up to +24 dB of upward compression: large gains by
            // design. For them the check is that the output does not grow: its peak in the
            // last quarter is at most four times its peak in the second.
            let stacking = matches!(kind, DeviceKind::EqEight | DeviceKind::MultibandDynamics);
            let blocks = 48_000 * 2 / 256;
            let mut quarter = [0f32; 4];
            for n in 0..blocks {
                for (a, b) in l.iter_mut().zip(r.iter_mut()) {
                    *a = (rand() * 2.0 - 1.0) * 1.5;
                    *b = (rand() * 2.0 - 1.0) * 1.5;
                }
                let ev: &[MidiEvent] = if std::mem::take(&mut first) { &hits } else { &[] };
                d.dev.process(ev, &mut l, &mut r, &ctx);
                assert!(l.iter().chain(r.iter()).all(|x| x.is_finite()), "{kind:?} round {round} went non-finite");
                let peak = l.iter().chain(r.iter()).fold(0f32, |m, x| m.max(x.abs()));
                let q = &mut quarter[n * 4 / blocks];
                *q = q.max(peak);
                assert!(stacking || peak < 200.0, "{kind:?} round {round} runaway peak {peak}");
            }
            assert!(!stacking || quarter[3] <= 4.0 * quarter[1], "{kind:?} round {round} grows: {quarter:?}");
        }
    }
}

#[test]
fn fx_chain_insert_move_remove_returns_devices_for_freeing() {
    let (mut e, mut c) = create(48_000.0);
    for k in [DeviceKind::Delay, DeviceKind::Reverb, DeviceKind::Filter] {
        let d = c.device(k);
        c.send(Cmd::InsertFx { track: 0, index: 99, dev: d });
    }
    c.send(Cmd::MoveFx { track: 0, from: 0, to: 2 });
    c.send(Cmd::RemoveFx { track: 0, index: 0 });
    c.send(Cmd::ResetTrack(0));
    render(&mut e, 256, 256);
    // Collect must not panic and must drain what the engine returned.
    c.collect();
    let (pl, pr) = (
        e.shared().tracks[0].peak_l.load(std::sync::atomic::Ordering::Relaxed),
        e.shared().tracks[0].peak_r.load(std::sync::atomic::Ordering::Relaxed),
    );
    assert_eq!((pl, pr), (0, 0));
}

#[test]
fn bad_indices_are_ignored() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 200, slot: 0, clip: clip_with(&[(KICK, 0)], 16) });
    c.send(Cmd::SetClip { track: 0, slot: MAX_SLOTS as u16, clip: clip_with(&[(KICK, 0)], 16) });
    c.send(Cmd::SetMidiChannel(99, 3));
    c.send(Cmd::Launch { track: 99, slot: 0 });
    c.send(Cmd::SetParam { track: 0, slot: 5, param: 999, value: f32::NAN });
    c.send(Cmd::SetVolume(0, f32::NAN));
    render(&mut e, 1024, 256);
}

/// Records the MIDI it receives, to check what the engine sends to instruments.
struct Probe(std::sync::Arc<std::sync::Mutex<Vec<(u64, MidiEvent)>>>, u64);

impl Device for Probe {
    fn process(&mut self, events: &[MidiEvent], l: &mut [f32], _r: &mut [f32], _ctx: &ProcessCtx) {
        let mut log = self.0.lock().unwrap();
        for e in events {
            log.push((self.1 + e.offset as u64, *e));
        }
        self.1 += l.len() as u64;
    }
}

fn probe_track(c: &mut seqbeat_engine::Controller) -> std::sync::Arc<std::sync::Mutex<Vec<(u64, MidiEvent)>>> {
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let slot = seqbeat_engine::DeviceSlot::plugin(Box::new(Probe(log.clone(), 0)), true);
    c.send(Cmd::SetInstrument(0, Some(slot)));
    log
}

#[test]
fn notes_become_paired_midi_on_and_off_at_exact_samples_on_the_track_channel() {
    let (mut e, mut c) = setup();
    let log = probe_track(&mut c);
    c.send(Cmd::SetMidiChannel(0, 9));
    // Note at step 2, two steps long, in a one-bar clip.
    let clip = seqbeat_engine::Clip::new(16 * STEP_TICKS, &[seqbeat_engine::Note::new(2 * STEP_TICKS, 2 * STEP_TICKS, 60, 90)]);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 16 * SPS + 3 * SPS, 100);
    let got: Vec<(u64, u8, u8, u8)> = log.lock().unwrap().iter().map(|(t, m)| (*t, m.status, m.d1, m.d2)).collect();
    let s = SPS as u64;
    assert_eq!(got, vec![(2 * s, 0x99, 60, 90), (4 * s, 0x89, 60, 64), (18 * s, 0x99, 60, 90)]);
}

#[test]
fn stopping_releases_held_notes() {
    let (mut e, mut c) = setup();
    let log = probe_track(&mut c);
    let clip = seqbeat_engine::Clip::new(16 * STEP_TICKS, &[seqbeat_engine::Note::new(0, 8 * STEP_TICKS, 48, 100)]);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 2 * SPS, 128);
    c.send(Cmd::Stop);
    render(&mut e, 256, 128);
    let got: Vec<(u8, u8)> = log.lock().unwrap().iter().map(|(_, m)| (m.status, m.d1)).collect();
    assert_eq!(got, vec![(0x90, 48), (0x80, 48)]);
}

#[test]
fn master_at_zero_outputs_silence_and_meters_zero() {
    let (mut e, mut c) = setup();
    with_box(&mut c, 0);
    let busy: Vec<(u8, u32)> = (0..16).map(|s| (KICK, s)).collect();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: clip_with(&busy, 16) });
    c.send(Cmd::SetVolume(MASTER as u8, 0.0));
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 4800, 128); // let the 5 ms fader smoothing settle
    let sh = e.shared().clone();
    let m = &sh.tracks[MASTER];
    m.peak_l.swap(0, std::sync::atomic::Ordering::Relaxed);
    m.peak_r.swap(0, std::sync::atomic::Ordering::Relaxed);
    let out = render(&mut e, 48_000, 128);
    let peak = out.iter().fold(0f32, |a, x| a.max(x.abs()));
    let meter = f32::from_bits(m.peak_l.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!((peak, meter), (0.0, 0.0), "master at zero must be silent: out peak {peak}, meter {meter}");
}

// ---- audio clips ------------------------------------------------------------------

use seqbeat_engine::{BAR_TICKS, Clip, MAX_SCENES, Sample};

/// Frames whose left channel is louder than `thr`.
fn hits(buf: &[f32], thr: f32) -> Vec<usize> {
    buf.chunks(2).enumerate().filter(|(_, f)| f[0].abs() > thr).map(|(i, _)| i).collect()
}

fn impulses(frames: usize, at: &[usize]) -> Vec<f32> {
    let mut v = vec![0.0; frames];
    for &i in at {
        v[i] = 0.5;
    }
    v
}

#[test]
fn audio_clip_plays_from_the_launch_sample_and_loops_at_the_clip_end() {
    // One bar at 120 BPM is 96000 frames. No instrument on the track: audio still plays.
    let (mut e, mut c) = setup();
    let s = Sample::new(&impulses(2000, &[0, 1000]), None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS, s, 1.0, false) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let out = render(&mut e, 96_000 + 2000, 128);
    assert_eq!(hits(&out, 0.1), vec![0, 1000, 96_000, 97_000]);
}

#[test]
fn arrangement_audio_clip_from_the_pool_starts_at_its_position_and_pool_slots_do_not_launch() {
    let (mut e, mut c) = setup();
    let pool = MAX_SCENES as u16;
    let s = Sample::new(&impulses(2000, &[0]), None);
    c.send(Cmd::SetClip { track: 0, slot: pool, clip: Clip::audio(BAR_TICKS, s, 1.0, false) });
    c.send(Cmd::ArrAdd { track: 0, clip: ArrClip { start: BAR_TICKS, len: BAR_TICKS, slot: pool } });
    c.send(Cmd::Launch { track: 0, slot: pool });
    c.send(Cmd::Play);
    let out = render(&mut e, 3 * 96_000, 256);
    assert_eq!(hits(&out, 0.1), vec![96_000]);
    assert_eq!(e.shared().tracks[0].playing_slot.load(std::sync::atomic::Ordering::Relaxed), -1);
}

#[test]
fn fit_stretches_the_whole_sample_over_the_clip() {
    // 10000 frames fitted to one bar: frame 5000 of the sample lands at output 48000.
    let (mut e, mut c) = setup();
    let s = Sample::new(&impulses(10_000, &[5000]), None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS, s, 1.0, true) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let out = render(&mut e, 96_000, 128);
    // The band-limited read rings around the impulse: its main lobe is what lands.
    let h = hits(&out, 0.25);
    assert!(!h.is_empty() && h.iter().all(|&i| (47_990..=48_010).contains(&i)), "{h:?}");
}

#[test]
fn audio_clip_fades_out_before_its_end_and_restarts_at_full_level() {
    // A one-step clip (6000 frames) over a constant sample longer than the clip.
    let (mut e, mut c) = setup();
    let s = Sample::new(&vec![0.5; 20_000], None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(STEP_TICKS, s, 1.0, false) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let out = render(&mut e, 12_000, 128);
    let l = |i: usize| out[i * 2];
    let full = l(3000);
    assert!(full > 0.1);
    assert!(l(5999) < full * 0.05, "end of clip not faded: {} vs {full}", l(5999));
    assert!((l(5936 - 1) - full).abs() < 1e-4, "fade starts too early");
    assert!((l(6000) - full).abs() < 1e-4, "loop does not restart at full level: {}", l(6000));
}

#[test]
fn global_quantization_controls_launch_timing() {
    use std::sync::atomic::Ordering::Relaxed;
    let (mut e, mut c) = setup(); // 120 BPM, 48 kHz -> 1 beat = 24_000 frames, 1 bar = 96_000 frames
    let s = Sample::new(&impulses(2000, &[0]), None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS, s, 1.0, false) });

    // None (0 ticks): launching while playing starts immediately on the next render.
    c.send(Cmd::SetQuantization(0));
    c.send(Cmd::Play);
    render(&mut e, 1000, 256);
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 256, 256);
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), 0);

    // 1/4 note (BAR_TICKS / 4): launching after play starts waits until the next beat (24_000 frames).
    let (mut e, mut c) = setup();
    let s = Sample::new(&impulses(2000, &[0]), None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS, s, 1.0, false) });
    c.send(Cmd::SetQuantization(BAR_TICKS / 4));
    c.send(Cmd::Play);
    render(&mut e, 1000, 256);
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 10_000, 256);
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), -1);
    assert_eq!(e.shared().tracks[0].queued.load(Relaxed), 0);
    render(&mut e, 14_000, 256);
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), 0);

    // 2 Bars (2 * BAR_TICKS): stays queued past bar 1 (96_000), launches at bar 2 (192_000).
    let (mut e, mut c) = setup();
    let s = Sample::new(&impulses(2000, &[0]), None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS, s, 1.0, false) });
    c.send(Cmd::SetQuantization(2 * BAR_TICKS));
    c.send(Cmd::Play);
    render(&mut e, 1000, 256);
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 100_000, 256);
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), -1);
    assert_eq!(e.shared().tracks[0].queued.load(Relaxed), 0);
    render(&mut e, 92_000, 256);
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), 0);
}

#[test]
fn tempo_nudge_shifts_clock_speed_without_changing_bpm() {
    use std::sync::atomic::Ordering::Relaxed;
    let (mut e, mut c) = setup(); // 120 BPM, 48 kHz -> 24_000 frames = 1 beat = 480 ticks
    c.send(Cmd::Play);
    render(&mut e, 24_000, 256);
    let normal = f64::from_bits(e.shared().song_pos.load(Relaxed));

    let (mut e, mut c) = setup();
    c.send(Cmd::SetNudge(0.05)); // +5%
    c.send(Cmd::Play);
    render(&mut e, 24_000, 256);
    let fast = f64::from_bits(e.shared().song_pos.load(Relaxed));
    assert!((fast / normal - 1.05).abs() < 0.005, "fast={fast} normal={normal}");

    let (mut e, mut c) = setup();
    c.send(Cmd::SetNudge(-0.05)); // -5%
    c.send(Cmd::Play);
    render(&mut e, 24_000, 256);
    let slow = f64::from_bits(e.shared().song_pos.load(Relaxed));
    assert!((slow / normal - 0.95).abs() < 0.005, "slow={slow} normal={normal}");
}

#[test]
fn master_freeze_captures_and_loops_without_silence_when_source_stops() {
    let (mut e, mut c) = setup(); // 120 BPM, 48 kHz
    let s = Sample::new(&vec![0.4; 48_000 * 4], None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS * 4, s, 1.0, false) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 24_000, 256);

    // Freeze last 0.25 bar (24_000 frames) and mute track 0: output must still keep looping!
    c.send(Cmd::SetFreeze { on: true, bars: 0.25 });
    c.send(Cmd::SetMute(0, true));
    let frozen = render(&mut e, 12_000, 256);
    let peak_frozen = frozen.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
    assert!(peak_frozen > 0.2, "freeze loop should play captured audio, got peak {peak_frozen}");

    // Unfreeze with track 0 still muted: after the limiter lookahead + mute ramp, output drops to silence.
    c.send(Cmd::SetFreeze { on: false, bars: 0.25 });
    let live = render(&mut e, 4096, 256);
    let tail = &live[live.len() / 2..];
    let peak_live = tail.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
    assert!(peak_live < 0.05, "unfrozen muted output should drop to silence, got {peak_live}");
}

#[test]
fn follow_action_next_and_stop_trigger_automatically() {
    use std::sync::atomic::Ordering::Relaxed;
    let (mut e, mut c) = setup(); // 120 BPM, 48 kHz -> 1 bar = 96_000 frames
    let s0 = Sample::new(&vec![0.2; 48_000], None);
    let s1 = Sample::new(&vec![0.2; 48_000], None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS, s0, 1.0, false) });
    c.send(Cmd::SetClip { track: 0, slot: 1, clip: Clip::audio(BAR_TICKS, s1, 1.0, false) });
    c.send(Cmd::SetFollowAction { track: 0, slot: 0, action: seqbeat_engine::FollowAction::Next, after_ticks: BAR_TICKS / 2 });
    c.send(Cmd::SetFollowAction { track: 0, slot: 1, action: seqbeat_engine::FollowAction::Stop, after_ticks: BAR_TICKS / 2 });
    c.send(Cmd::Launch { track: 0, slot: 0 });

    render(&mut e, 24_000, 256); // 0.25 bar: still on slot 0
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), 0);

    render(&mut e, 30_000, 256); // past 0.5 bar: should advance to slot 1
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), 1);

    render(&mut e, 55_000, 256); // past 0.5 bar on slot 1: should stop
    assert_eq!(e.shared().tracks[0].playing_slot.load(Relaxed), -1);
}

#[test]
fn unwarped_audio_clip_stays_continuous_across_live_bpm_jump() {
    use std::f64::consts::TAU;
    let (mut e, mut c) = setup(); // 120 BPM, 48 kHz
    let f0 = 220.0;
    let data: Vec<f32> = (0..96_000).map(|i| (0.5 * (TAU * f0 * i as f64 / SR as f64).sin()) as f32).collect();
    let sample = Sample::new(&data, Some(&data));
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS * 4, sample, 1.0, false) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let a = render(&mut e, 24_000, 256); // 0.5 s at 120 BPM
    c.send(Cmd::SetBpm(160.0));
    let b = render(&mut e, 24_000, 256); // 0.5 s at 160 BPM
    let a_l: Vec<f32> = a.chunks(2).map(|x| x[0]).collect();
    let b_l: Vec<f32> = b.chunks(2).map(|x| x[0]).collect();
    let seam = (b_l[0] - a_l[a_l.len() - 1]).abs();
    let max_expected_step = (0.5 * TAU * f0 / SR as f64) as f32;
    let max_b_step = b_l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    assert!(seam < max_expected_step * 1.5, "unwarped jump click at BPM change: seam={seam} vs limit={max_expected_step}");
    assert!(max_b_step < max_expected_step * 1.5, "unexpected discontinuity after BPM jump: {max_b_step}");
}

#[test]
fn cue_out_routes_soloed_tracks_to_outputs_3_4() {
    let (mut e, mut c) = setup();
    let s0 = Sample::new(&vec![0.25; 48_000], None);
    let s1 = Sample::new(&vec![0.15; 48_000], None);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: Clip::audio(BAR_TICKS * 4, s0, 1.0, false) });
    c.send(Cmd::SetClip { track: 1, slot: 0, clip: Clip::audio(BAR_TICKS * 4, s1, 1.0, false) });
    c.send(Cmd::SetCueOut(true));
    c.send(Cmd::SetSolo(1, true));
    c.send(Cmd::Launch { track: 0, slot: 0 });
    c.send(Cmd::Launch { track: 1, slot: 0 });

    // Render 4-channel interleaved audio (warm up past fader ramp, then inspect).
    let mut buf = vec![0.0f32; 256 * 4];
    for _ in 0..20 {
        e.process(&mut buf, 4);
    }
    let last = buf.len() - 4;
    let main_l = buf[last];
    let cue_l = buf[last + 2];
    assert!((main_l - 0.40).abs() < 0.02, "Main 1-2 should keep both tracks (0.40), got {main_l}");
    assert!((cue_l - 0.15).abs() < 0.02, "Cue 3-4 should carry only soloed track 1 (0.15), got {cue_l}");
}
