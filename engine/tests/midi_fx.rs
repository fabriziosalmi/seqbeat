//! MIDI effects: each device's output on exact samples, block-size independence, and no
//! note ever left sounding, for each device alone and for whole chains in the engine.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use seqbeat_engine::device::{Device, MidiEvent, ProcessCtx};
use seqbeat_engine::midi::{MidiBuf, MidiCtx, MidiSlot, is_marker, is_off, is_on, marker, note_off, note_on};
use seqbeat_engine::{Clip, Cmd, DeviceKind, Note, STEP_TICKS};

/// Ticks per sample at 120 BPM, 48 kHz.
const TPS: f64 = 0.04;
const MIDI_KINDS: [DeviceKind; 5] =
    [DeviceKind::Arpeggiator, DeviceKind::Chord, DeviceKind::Scale, DeviceKind::NoteLength, DeviceKind::Velocity];

type Ev = (u64, u8, u8, u8);

fn slot(kind: DeviceKind, params: &[(usize, f32)]) -> MidiSlot {
    let mut s = MidiSlot::new(kind);
    for &(i, v) in params {
        s.set_param(i, v);
    }
    s
}

/// Runs one effect over `input` (absolute samples, sorted) for `total` samples in blocks
/// from `block`, at `tps(sample)` ticks per sample from tick 0. Returns its raw output,
/// sorted as the chain sorts it, in absolute samples.
fn drive(s: &mut MidiSlot, input: &[(u64, MidiEvent)], total: u64, mut block: impl FnMut() -> u64, tps: impl Fn(u64) -> f64) -> Vec<Ev> {
    let (mut t, mut tick, mut i) = (0u64, 0.0f64, 0usize);
    let mut out = MidiBuf::new();
    let mut got = Vec::new();
    let mut evs = Vec::new();
    while t < total {
        let n = block().clamp(1, total - t);
        evs.clear();
        while i < input.len() && input[i].0 < t + n {
            evs.push(MidiEvent { offset: (input[i].0 - t) as u32, ..input[i].1 });
            i += 1;
        }
        let tp = tps(t);
        out.clear();
        s.dev.process(&evs, &mut out, &MidiCtx { tick, tps: tp, frames: n as u32, channel: 0 });
        out.sort();
        got.extend(out.as_slice().iter().map(|e| (t + e.offset as u64, e.status, e.d1, e.d2)));
        tick += n as f64 * tp;
        t += n;
    }
    got
}

fn on(t: u64, p: u8, v: u8) -> (u64, MidiEvent) {
    (t, note_on(0, 0, p, v))
}
fn off(t: u64, p: u8) -> (u64, MidiEvent) {
    (t, note_off(0, 0, p))
}

/// Note-ons as (sample, pitch, velocity).
fn ons(evs: &[Ev]) -> Vec<(u64, u8, u8)> {
    evs.iter().filter(|e| e.1 & 0xF0 == 0x90 && e.3 > 0).map(|e| (e.0, e.2, e.3)).collect()
}
fn offs(evs: &[Ev]) -> Vec<(u64, u8)> {
    evs.iter().filter(|e| e.1 & 0xF0 == 0x80).map(|e| (e.0, e.2)).collect()
}

/// Checks that a stream keeps every note balanced: no note-off without a sounding note,
/// no note-on of a sounding pitch, nothing sounding at a marker or at the end. Returns
/// the first problem.
fn balance(evs: &[Ev]) -> Result<(), String> {
    let mut sounding = [false; 128];
    for &(t, st, d1, d2) in evs {
        let e = MidiEvent { offset: 0, status: st, d1, d2 };
        if is_on(&e) {
            if sounding[d1 as usize] {
                return Err(format!("note-on of sounding {d1} at {t}"));
            }
            sounding[d1 as usize] = true;
        } else if is_off(&e) {
            if !sounding[d1 as usize] {
                return Err(format!("note-off of silent {d1} at {t}"));
            }
            sounding[d1 as usize] = false;
        } else if is_marker(&e)
            && let Some(p) = sounding.iter().position(|&s| s)
        {
            return Err(format!("{p} still sounding at the marker at {t}"));
        }
    }
    match sounding.iter().position(|&s| s) {
        Some(p) => Err(format!("{p} still sounding at the end")),
        None => Ok(()),
    }
}

/// Block sizes that cycle through odd lengths, so grid points fall inside blocks.
fn sizes(list: &'static [u64]) -> impl FnMut() -> u64 {
    let mut k = 0;
    move || {
        k += 1;
        list[k % list.len()]
    }
}

// ---- arpeggiator ----------------------------------------------------------------

fn chord_held(len: u64) -> Vec<(u64, MidiEvent)> {
    vec![on(0, 60, 100), on(0, 64, 90), on(0, 67, 80), off(len, 60), off(len, 64), off(len, 67)]
}

#[test]
fn arpeggiator_plays_up_on_the_sixteenth_grid_with_the_gate() {
    let mut s = slot(DeviceKind::Arpeggiator, &[]);
    let got = drive(&mut s, &chord_held(48_000), 96_000, sizes(&[256]), |_| TPS);
    let pitches = [60, 64, 67, 60, 64, 67, 60, 64];
    let vels = [100, 90, 80, 100, 90, 80, 100, 90];
    let want: Vec<(u64, u8, u8)> = (0..8).map(|k| (k as u64 * 6000, pitches[k], vels[k])).collect();
    assert_eq!(ons(&got), want);
    let want_offs: Vec<(u64, u8)> = (0..8).map(|k| (k as u64 * 6000 + 3000, pitches[k])).collect();
    assert_eq!(offs(&got), want_offs);
    balance(&got).unwrap();
}

#[test]
fn arpeggiator_output_does_not_depend_on_block_sizes() {
    let input = chord_held(50_000);
    let mut a = slot(DeviceKind::Arpeggiator, &[(3, 0.9)]);
    let reference = drive(&mut a, &input, 96_000, sizes(&[256]), |_| TPS);
    for list in [&[1u64][..], &[7], &[117, 3, 256, 64], &[5999, 1, 6001]] {
        let mut b = slot(DeviceKind::Arpeggiator, &[(3, 0.9)]);
        assert_eq!(drive(&mut b, &input, 96_000, sizes(list), |_| TPS), reference, "blocks {list:?}");
    }
}

#[test]
fn arpeggiator_styles_octaves_and_rates() {
    let first = |params: &[(usize, f32)], input: &[(u64, MidiEvent)]| {
        let mut s = slot(DeviceKind::Arpeggiator, params);
        let got = drive(&mut s, input, 96_000, sizes(&[100]), |_| TPS);
        balance(&got).unwrap();
        ons(&got).into_iter().map(|o| (o.0, o.1)).collect::<Vec<_>>()
    };
    let held = chord_held(96_000);
    let at = |ps: &[u8], step: u64| ps.iter().enumerate().map(|(k, &p)| (k as u64 * step, p)).collect::<Vec<_>>();
    // Down.
    assert_eq!(first(&[(0, 1.0)], &held)[..6], at(&[67, 64, 60, 67, 64, 60], 6000)[..]);
    // Up-Down: the ends are not repeated.
    assert_eq!(first(&[(0, 2.0)], &held)[..8], at(&[60, 64, 67, 64, 60, 64, 67, 64], 6000)[..]);
    // Two octaves up.
    assert_eq!(first(&[(2, 2.0)], &held)[..7], at(&[60, 64, 67, 72, 76, 79, 60], 6000)[..]);
    // As played: the order the notes came in.
    let played = vec![on(0, 67, 100), on(0, 60, 100), on(0, 64, 100), off(96_000, 60), off(96_000, 64), off(96_000, 67)];
    assert_eq!(first(&[(0, 4.0)], &played)[..4], at(&[67, 60, 64, 67], 6000)[..]);
    // 1/8T is 320 ticks: 8000 samples.
    assert_eq!(first(&[(1, 3.0)], &held)[..3], at(&[60, 64, 67], 8000)[..]);
    // Random stays on held notes and is the same every time.
    let r = first(&[(0, 3.0)], &held);
    assert!(r.iter().all(|o| [60, 64, 67].contains(&o.1)), "{r:?}");
    assert_eq!(r, first(&[(0, 3.0)], &held));
    assert!(r.iter().map(|o| o.1).collect::<std::collections::HashSet<_>>().len() == 3, "{r:?}");
}

#[test]
fn arpeggiator_starts_on_the_next_step_and_restarts_after_release() {
    let mut s = slot(DeviceKind::Arpeggiator, &[]);
    // Pressed at 1000 (between steps 0 and 1): the first note is at step 1. Released at
    // 20_000, pressed again at 30_000: the pattern starts again from its first note.
    let input = vec![on(1000, 64, 100), on(1000, 60, 100), off(20_000, 60), off(20_000, 64), on(30_000, 60, 100), on(30_000, 64, 100), off(50_000, 60), off(50_000, 64)];
    let got = drive(&mut s, &input, 60_000, sizes(&[333]), |_| TPS);
    let o: Vec<(u64, u8)> = ons(&got).into_iter().map(|o| (o.0, o.1)).collect();
    assert_eq!(o, vec![(6000, 60), (12_000, 64), (18_000, 60), (30_000, 60), (36_000, 64), (42_000, 60), (48_000, 64)]);
    balance(&got).unwrap();
}

// ---- chord, scale, note length, velocity ---------------------------------------

#[test]
fn chord_adds_its_shifts_and_shared_notes_end_with_the_last_input() {
    let mut s = slot(DeviceKind::Chord, &[(4, 0.5)]);
    // Defaults: +7 and +12. 60 gives 60 67 72; 67 gives 67 74 79, so 67 is shared.
    let input = vec![on(0, 60, 100), on(100, 67, 80), off(200, 60), off(300, 67)];
    let got = drive(&mut s, &input, 1000, sizes(&[64]), |_| TPS);
    assert_eq!(ons(&got), vec![(0, 60, 100), (0, 67, 50), (0, 72, 50), (100, 67, 80), (100, 74, 40), (100, 79, 40)]);
    // 67 is retriggered at 100 (off, on), survives the release of 60 and ends at 300.
    assert_eq!(offs(&got), vec![(100, 67), (200, 60), (200, 72), (300, 67), (300, 74), (300, 79)]);
    balance(&got).unwrap();
}

#[test]
fn scale_moves_every_pitch_to_the_nearest_scale_note_ties_down() {
    // C minor (the defaults), then D major (root 2, scale 0).
    for (params, root, degrees) in [(vec![], 0i32, vec![0, 2, 3, 5, 7, 8, 10]), (vec![(0, 2.0), (1, 0.0)], 2, vec![0, 2, 4, 5, 7, 9, 11])] {
        let mut s = slot(DeviceKind::Scale, &params);
        let input: Vec<(u64, MidiEvent)> = (0..128u8).flat_map(|p| [on(p as u64 * 10, p, 100), off(p as u64 * 10 + 5, p)]).collect();
        let got = drive(&mut s, &input, 1300, sizes(&[100]), |_| TPS);
        balance(&got).unwrap();
        let out: Vec<u8> = ons(&got).iter().map(|o| o.1).collect();
        assert_eq!(out.len(), 128);
        if root == 0 {
            // Halfway between two scale notes, the lower one wins.
            assert_eq!([out[64], out[61], out[69], out[71], out[60], out[62]], [63, 60, 68, 70, 60, 62]);
        }
        for p in 0..128i32 {
            let in_scale = |q: i32| (0..=127).contains(&q) && degrees.contains(&(q - root).rem_euclid(12));
            let best = (0..12).flat_map(|d| [p - d, p + d]).find(|&q| in_scale(q)).unwrap();
            assert_eq!(out[p as usize] as i32, best, "pitch {p}");
        }
    }
}

#[test]
fn note_length_ends_notes_at_their_length_in_ticks() {
    let len = |params: &[(usize, f32)], tps: fn(u64) -> f64| {
        let mut s = slot(DeviceKind::NoteLength, params);
        let got = drive(&mut s, &[on(0, 60, 100), off(100, 60)], 20_000, sizes(&[77]), tps);
        balance(&got).unwrap();
        offs(&got)
    };
    // 1/16 (the default) at 120 BPM: 240 ticks, 6000 samples; half the gate: 3000.
    assert_eq!(len(&[], |_| TPS), vec![(6000, 60)]);
    assert_eq!(len(&[(1, 0.5)], |_| TPS), vec![(3000, 60)]);
    // The tempo halves after 3003 samples (the block that starts at 2926 + 77): the
    // first 120.12 ticks at 0.04, the other 119.88 at 0.02 take 5994 samples: 8997.
    assert_eq!(len(&[], |t| if t < 3003 { TPS } else { TPS / 2.0 }), vec![(8997, 60)]);
    // A note played again before its end restarts it.
    let mut s = slot(DeviceKind::NoteLength, &[]);
    let got = drive(&mut s, &[on(0, 60, 100), on(4000, 60, 90)], 20_000, sizes(&[256]), |_| TPS);
    assert_eq!(offs(&got), vec![(4000, 60), (10_000, 60)]);
    assert_eq!(ons(&got), vec![(0, 60, 100), (4000, 60, 90)]);
}

#[test]
fn velocity_maps_the_range_bends_with_drive_and_spreads_at_random() {
    let run = |params: &[(usize, f32)]| {
        let mut s = slot(DeviceKind::Velocity, params);
        let input: Vec<(u64, MidiEvent)> = (1..=127u8).flat_map(|v| [on(v as u64 * 10, 60, v), off(v as u64 * 10 + 5, 60)]).collect();
        let got = drive(&mut s, &input, 1300, sizes(&[100]), |_| TPS);
        balance(&got).unwrap();
        ons(&got).iter().map(|o| o.2 as i32).collect::<Vec<_>>()
    };
    let identity: Vec<i32> = (1..=127).collect();
    assert_eq!(run(&[]), identity);
    let range = run(&[(1, 64.0), (2, 100.0)]);
    assert_eq!((range[0], range[126]), (64, 100));
    assert!(range.windows(2).all(|w| w[0] <= w[1]));
    // Drive +100 %: x^0.25, so 64 in (x = 0.5) comes out at 1 + 126 * 0.84 = 107.
    assert_eq!(run(&[(0, 1.0)])[63], 107);
    assert_eq!(run(&[(0, -1.0)])[63], 9);
    let spread = run(&[(3, 10.0)]);
    assert!(spread.iter().zip(&identity).all(|(a, b)| (a - b).abs() <= 10 && (1..=127).contains(a)));
    assert!(spread.iter().zip(&identity).filter(|(a, b)| a != b).count() > 100);
    assert_eq!(spread, run(&[(3, 10.0)]));
}

// ---- every effect, random input -------------------------------------------------

/// Random balanced input, as the engine produces it: retriggers come as off then on, and
/// a marker at a block start now and then. The marker comes after note-offs for every
/// held note, as from the engine, or without them, as from an effect before this one that
/// was switched off while it held notes: then this effect must release what it sounds.
#[test]
fn every_effect_keeps_notes_balanced_under_random_input_tempo_jumps_and_parameters() {
    let mut rng = 0x2468_ace1u32;
    let mut rand = move |n: u32| {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng % n.max(1)
    };
    for kind in MIDI_KINDS {
        for round in 0..40 {
            let mut s = MidiSlot::new(kind);
            let mut held = [false; 128];
            let mut tick = 0.0f64;
            let mut out = MidiBuf::new();
            let mut log: Vec<Ev> = Vec::new();
            let mut t = 0u64;
            for _ in 0..400 {
                let n = 1 + rand(700) as u64;
                let tps = [0.0, 0.0067, 0.04, 0.1333][rand(4) as usize];
                if rand(8) == 0 {
                    let i = rand(kind.params().len() as u32) as usize;
                    let p = kind.params()[i];
                    let v = match round % 3 {
                        0 => [p.min, p.max][rand(2) as usize],
                        _ => p.min + (p.max - p.min) * rand(1000) as f32 / 1000.0,
                    };
                    s.set_param(i, v);
                }
                if rand(30) == 0 {
                    tick += rand(5000) as f64; // the song moves
                }
                let mut evs: Vec<MidiEvent> = Vec::new();
                if rand(12) == 0 {
                    let clean = rand(2) == 0;
                    for p in 0..128u8 {
                        if held[p as usize] {
                            if clean {
                                evs.push(note_off(0, 0, p));
                            }
                            held[p as usize] = false;
                        }
                    }
                    evs.push(marker(0, 0));
                }
                let mut offs: Vec<u32> = (0..rand(6)).map(|_| rand(n as u32)).collect();
                offs.sort();
                let mut touched: Vec<(u32, u8)> = Vec::new();
                for o in offs {
                    let p = 48 + rand(24) as u8;
                    // One event (or one off-then-on) per pitch and sample, as finalize gives.
                    if touched.contains(&(o, p)) {
                        continue;
                    }
                    touched.push((o, p));
                    if held[p as usize] {
                        evs.push(note_off(0, o, p));
                        held[p as usize] = false;
                        if rand(2) == 0 {
                            continue;
                        }
                    }
                    evs.push(note_on(0, o, p, 1 + rand(127) as u8));
                    held[p as usize] = true;
                }
                // In the order the chain hands events on: by sample, each pitch off then on.
                let mut sorted = MidiBuf::new();
                sorted.extend(&evs);
                sorted.sort();
                out.clear();
                s.dev.process(sorted.as_slice(), &mut out, &MidiCtx { tick, tps, frames: n as u32, channel: 0 });
                out.sort();
                assert!(out.as_slice().iter().all(|e| (e.offset as u64) < n), "{kind:?}: event past the run");
                log.extend(out.as_slice().iter().map(|e| (t + e.offset as u64, e.status, e.d1, e.d2)));
                tick += n as f64 * tps;
                t += n;
            }
            // The engine's stop: offs for the held notes, then the marker.
            let mut evs: Vec<MidiEvent> = (0..128u8).filter(|&p| held[p as usize]).map(|p| note_off(0, 0, p)).collect();
            evs.push(marker(0, 0));
            out.clear();
            s.dev.process(&evs, &mut out, &MidiCtx { tick, tps: 0.04, frames: 64, channel: 0 });
            out.sort();
            log.extend(out.as_slice().iter().map(|e| (t + e.offset as u64, e.status, e.d1, e.d2)));
            if let Err(e) = balance(&log) {
                panic!("{kind:?} round {round}: {e}");
            }
        }
    }
}

// ---- in the engine ----------------------------------------------------------------

struct Probe(Arc<Mutex<Vec<(u64, MidiEvent)>>>, u64);

impl Device for Probe {
    fn process(&mut self, events: &[MidiEvent], l: &mut [f32], _r: &mut [f32], _ctx: &ProcessCtx) {
        let mut log = self.0.lock().unwrap();
        for e in events {
            log.push((self.1 + e.offset as u64, *e));
        }
        self.1 += l.len() as u64;
    }
}

fn probe_track(c: &mut seqbeat_engine::Controller) -> Arc<Mutex<Vec<(u64, MidiEvent)>>> {
    let log = Arc::new(Mutex::new(Vec::new()));
    c.send(Cmd::SetInstrument(0, Some(seqbeat_engine::DeviceSlot::plugin(Box::new(Probe(log.clone(), 0)), true))));
    log
}

fn heard(log: &Arc<Mutex<Vec<(u64, MidiEvent)>>>) -> Vec<Ev> {
    log.lock().unwrap().iter().map(|(t, e)| (*t, e.status, e.d1, e.d2)).collect()
}

#[test]
fn a_chain_in_the_engine_arpeggiates_the_clip_on_its_sixteenths_and_in_order() {
    let (mut e, mut c) = setup();
    let log = probe_track(&mut c);
    // A one-bar clip holding C and E for the whole bar.
    let clip = Clip::new(16 * STEP_TICKS, &[Note::new(0, 16 * STEP_TICKS, 60, 100), Note::new(0, 16 * STEP_TICKS, 64, 100)]);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip });
    // Chord (+7 +12) then Arpeggiator: six notes up, 1/16.
    c.send(Cmd::InsertMidiFx { track: 0, index: 0, dev: MidiSlot::new(DeviceKind::Chord) });
    c.send(Cmd::InsertMidiFx { track: 0, index: 1, dev: MidiSlot::new(DeviceKind::Arpeggiator) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render_raw(&mut e, 16 * SPS, 117);
    let got = heard(&log);
    let up = [60, 64, 67, 71, 72, 76];
    let want: Vec<(u64, u8, u8)> = (0..16).map(|k| ((k * SPS) as u64, up[k % 6], 100)).collect();
    assert_eq!(ons(&got), want);
    assert!(got.iter().all(|e| e.1 & 0xF0 != 0xB0), "the marker reached the instrument");
    // Swapped: the arpeggiator plays C E, the chord stacks each step.
    c.send(Cmd::MoveMidiFx { track: 0, from: 1, to: 0 });
    log.lock().unwrap().clear();
    render_raw(&mut e, 16 * SPS, 117);
    let steps: Vec<u8> = ons(&heard(&log)).iter().take(6).map(|o| o.1).collect();
    assert_eq!(steps, vec![60, 67, 72, 64, 71, 76]);
}

#[test]
fn no_note_is_left_sounding_through_launches_stops_and_chain_edits() {
    let (mut e, mut c) = setup();
    let log = probe_track(&mut c);
    let mut rng = 0x1357_9bdfu32;
    let mut rand = move |n: u32| {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng % n.max(1)
    };
    for slot in 0..4u16 {
        let notes: Vec<Note> = (0..12)
            .map(|_| Note::new(rand(16) * STEP_TICKS, (1 + rand(20)) * STEP_TICKS / 2, 48 + rand(24) as u8, 1 + rand(127) as u8))
            .collect();
        c.send(Cmd::SetClip { track: 0, slot, clip: Clip::new((4 + 4 * slot as u32) * STEP_TICKS * 4, &notes) });
    }
    let mut count = 0usize;
    for _ in 0..8000 {
        match rand(14) {
            0..=2 => {
                c.send(Cmd::Launch { track: 0, slot: rand(4) as u16 });
            }
            3 => {
                c.send(Cmd::StopTrack(0));
            }
            4 => {
                c.send(Cmd::Stop);
            }
            5 => {
                c.send(Cmd::Play);
            }
            6 if count < 4 => {
                let kind = MIDI_KINDS[rand(5) as usize];
                c.send(Cmd::InsertMidiFx { track: 0, index: rand(4) as u8, dev: MidiSlot::new(kind) });
                count += 1;
            }
            7 if count > 0 => {
                c.send(Cmd::RemoveMidiFx { track: 0, index: rand(count as u32) as u8 });
                count -= 1;
            }
            8 if count > 1 => {
                c.send(Cmd::MoveMidiFx { track: 0, from: rand(count as u32) as u8, to: rand(count as u32) as u8 });
            }
            9 if count > 0 => {
                c.send(Cmd::SetDeviceOn { track: 0, slot: -2 - rand(count as u32) as i8, on: rand(2) == 0 });
            }
            10 if count > 0 => {
                let slot = -2 - rand(count as u32) as i8;
                c.send(Cmd::SetParam { track: 0, slot, param: rand(5) as u16, value: rand(128) as f32 / 10.0 });
            }
            11 => {
                c.send(Cmd::SetBpm(60.0 + rand(200) as f32));
            }
            12 => {
                c.send(Cmd::Locate(rand(16) * STEP_TICKS * 4));
            }
            _ => {}
        }
        render(&mut e, 1 + rand(3000) as usize, 1 + rand(300) as usize);
    }
    c.send(Cmd::Stop);
    render(&mut e, 512, 128);
    let got = heard(&log);
    assert!(ons(&got).len() > 2000, "too few notes to mean anything: {}", ons(&got).len());
    balance(&got).unwrap();
}

#[test]
fn a_bypassed_effect_passes_the_notes_unchanged() {
    let (mut e, mut c) = setup();
    let log = probe_track(&mut c);
    let clip = Clip::new(16 * STEP_TICKS, &[Note::new(2 * STEP_TICKS, 2 * STEP_TICKS, 60, 90)]);
    c.send(Cmd::SetClip { track: 0, slot: 0, clip });
    c.send(Cmd::InsertMidiFx { track: 0, index: 0, dev: MidiSlot::new(DeviceKind::Chord) });
    c.send(Cmd::SetDeviceOn { track: 0, slot: -2, on: false });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    render(&mut e, 16 * SPS, 100);
    let s = SPS as u64;
    assert_eq!(heard(&log), vec![(2 * s, 0x90, 60, 90), (4 * s, 0x80, 60, 64)]);
}
