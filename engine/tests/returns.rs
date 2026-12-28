//! Return tracks, post-fader sends, and scenes and pool slots past 255.

mod common;

use std::sync::atomic::Ordering::Relaxed;

use common::*;
use seqbeat_engine::{ArrClip, BAR_TICKS, Clip, Cmd, Controller, Engine, MAX_SCENES, MAX_SLOTS, RETURN0, Sample};

/// An audio clip holding a constant level for ten seconds, four bars long at 120 BPM.
fn dc(level: f32) -> Box<Clip> {
    let v = vec![level; 480_000];
    Clip::audio(BAR_TICKS * 4, Sample::new(&v, None), 1.0, false)
}

/// Plays clip slot 0 on the given tracks, skips the first 0.1 s (fader and send ramps,
/// 5 ms time constant), then returns the next 0.5 s of output.
fn steady(e: &mut Engine, c: &mut Controller, tracks: &[u8]) -> Vec<f32> {
    for &t in tracks {
        c.send(Cmd::Launch { track: t, slot: 0 });
    }
    render(e, 4800, 256);
    render(e, 24_000, 256)
}

fn assert_level(out: &[f32], want: f32, what: &str) {
    let (lo, hi) = out.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
    assert!((lo - want).abs() < 1e-4 && (hi - want).abs() < 1e-4, "{what}: output between {lo} and {hi}, expected {want}");
}

fn return_peak(c: &Controller, j: usize) -> f32 {
    f32::from_bits(c.shared.tracks[RETURN0 + j].peak_l.swap(0, Relaxed))
}

#[test]
fn a_send_adds_the_post_fader_signal_through_the_return() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: dc(0.5) });
    c.send(Cmd::SetVolume(0, 0.8));
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 0.5 });
    c.send(Cmd::SetVolume(RETURN0 as u8, 0.5));
    render(&mut e, 4800, 256);
    // Direct 0.5 * 0.8 = 0.4; send 0.4 * 0.5 = 0.2 into return A, its fader 0.5: 0.1.
    let out = steady(&mut e, &mut c, &[0]);
    assert_level(&out, 0.5, "track plus return");
    assert!((return_peak(&c, 0) - 0.1).abs() < 1e-4);
    assert_eq!(return_peak(&c, 1), 0.0, "return B received nothing");
}

#[test]
fn a_muted_track_sends_nothing_and_a_muted_return_passes_nothing() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: dc(0.5) });
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 1.0 });
    c.send(Cmd::SetMute(RETURN0 as u8, true));
    let out = steady(&mut e, &mut c, &[0]);
    assert_level(&out, 0.5, "muted return");
    c.send(Cmd::SetMute(RETURN0 as u8, false));
    c.send(Cmd::SetMute(0, true));
    render(&mut e, 4800, 256);
    return_peak(&c, 0);
    let out = render(&mut e, 24_000, 256);
    assert_level(&out, 0.0, "muted track");
    assert_eq!(return_peak(&c, 0), 0.0, "a muted track still fed the return");
}

#[test]
fn solo_silences_the_other_tracks_and_their_sends_but_not_the_returns() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: dc(0.5) });
    c.send(Cmd::SetClip { track: 1, slot: 0, clip: dc(0.2) });
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 1.0 });
    c.send(Cmd::SetSend { track: 1, ret: 0, gain: 1.0 });
    c.send(Cmd::SetSolo(1, true));
    // Track 1 direct 0.2, its send 0.2 through return A; track 0 and its send are silent.
    let out = steady(&mut e, &mut c, &[0, 1]);
    assert_level(&out, 0.4, "solo");
}

#[test]
fn a_send_change_ramps_instead_of_clicking() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: dc(0.5) });
    c.send(Cmd::SetVolume(0, 0.8));
    let before = steady(&mut e, &mut c, &[0]);
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 1.0 });
    let out = render(&mut e, 4800, 256);
    // The change lands on the first frame of this render: compare from the last frame before it.
    let left: Vec<f32> = std::iter::once(before[before.len() - 2]).chain(out.chunks(2).map(|f| f[0])).collect();
    let jump = left.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    // From 0.4 to 0.8 (under the limiter) with a 5 ms (240 frame) time constant: the
    // largest step is 0.4 / 240, about 0.0017.
    assert!(jump < 0.002, "largest step between samples {jump}");
    assert!((out[out.len() - 2] - 0.8).abs() < 1e-3, "ends at {}", out[out.len() - 2]);
}

#[test]
fn scenes_and_pool_slots_past_255_play() {
    let (mut e, mut c) = setup();
    let scene = (MAX_SCENES - 1) as u16;
    c.send(Cmd::SetClip { track: 0, slot: scene, clip: dc(0.25) });
    c.send(Cmd::LaunchScene(scene));
    render(&mut e, 4800, 256);
    assert_eq!(c.shared.tracks[0].playing_slot.load(Relaxed), scene as i32);
    assert_level(&render(&mut e, 24_000, 256), 0.25, "scene 512");

    let (mut e, mut c) = setup();
    let pool = (MAX_SLOTS - 1) as u16;
    c.send(Cmd::SetClip { track: 0, slot: pool, clip: dc(0.25) });
    c.send(Cmd::ArrAdd { track: 0, clip: ArrClip { start: 0, len: BAR_TICKS * 4, slot: pool } });
    c.send(Cmd::Play);
    render(&mut e, 4800, 256);
    assert_level(&render(&mut e, 24_000, 256), 0.25, "last pool slot");
}

#[test]
fn a_pre_fader_return_receives_signal_even_when_the_track_is_muted() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: dc(0.5) });
    c.send(Cmd::SetVolume(0, 1.0));
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 1.0 });
    c.send(Cmd::SetMute(0, true));

    // Post-fader (default): muted track sends nothing.
    let out = steady(&mut e, &mut c, &[0]);
    assert_level(&out, 0.0, "post-fader muted");

    // Pre-fader: muted track still feeds return 0.
    c.send(Cmd::SetReturnPreFader { ret: 0, pre: true });
    let out = steady(&mut e, &mut c, &[0]);
    assert_level(&out, 0.5, "pre-fader muted");
}

#[test]
fn a_return_can_send_forward_to_another_return_but_not_backward() {
    use seqbeat_engine::RETURN0;
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: dc(0.25) });
    c.send(Cmd::SetVolume(0, 0.0));
    c.send(Cmd::SetReturnPreFader { ret: 0, pre: true });
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 1.0 });
    // Return 0 -> Return 1 (forward: allowed). Both returns feed master: 0.25 + 0.25 = 0.5.
    c.send(Cmd::SetSend { track: RETURN0 as u8, ret: 1, gain: 1.0 });
    // Attempt backward send Return 1 -> Return 0: ignored (no feedback loop).
    c.send(Cmd::SetSend { track: (RETURN0 + 1) as u8, ret: 0, gain: 1.0 });
    let out = steady(&mut e, &mut c, &[0]);
    assert_level(&out, 0.5, "return 0 -> return 1 forward send");
}

#[test]
fn a_pre_fader_return_stays_aligned_with_pdc() {
    let (mut e, mut c) = setup();
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: dc(0.5) });
    c.send(Cmd::SetClip { track: 1, slot: 0, clip: dc(0.25) });
    // Track 0 has a latent limiter (177 frames), track 1 has none.
    let lim = c.device(seqbeat_engine::DeviceKind::Limiter);
    c.send(Cmd::InsertFx { track: 0, index: 0, dev: lim });
    c.send(Cmd::SetReturnPreFader { ret: 0, pre: true });
    c.send(Cmd::SetSend { track: 0, ret: 0, gain: 1.0 });
    c.send(Cmd::SetSend { track: 1, ret: 0, gain: 1.0 });
    c.send(Cmd::SetVolume(0, 0.0));
    c.send(Cmd::SetVolume(1, 0.0));
    let out = steady(&mut e, &mut c, &[0, 1]);
    // Both pre-fader feeds are time-aligned to the latent track and sum cleanly to 0.75.
    assert_level(&out, 0.75, "pre-fader PDC aligned sum");
    assert_eq!(e.pdc_plan().send[1], 177);
}
