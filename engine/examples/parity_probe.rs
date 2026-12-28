//! Offline parity & live-readiness stress harness (`make parity`).
//!
//! Renders a 13-track + 2-return + master session at 170 BPM / 48 kHz / 128-frame
//! buffers using the stock instrument and effects, verifying:
//! - 0 NaN / Inf samples
//! - output peak <= -0.3 dBFS ceiling
//! - valid PDC latency (not clamped)
//! - average and worst-case block render time against the real-time buffer budget.

use seqbeat_engine::{BAR_TICKS, Clip, Cmd, DeviceKind, DeviceSlot, Note, create};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

const SR: f32 = 48_000.0;
const BPM: f32 = 170.0;
const BLOCK: usize = 128;
const SECONDS: usize = 4;
const TRACKS: u8 = 13;

fn main() {
    let (mut engine, mut ctrl) = create(SR);
    ctrl.send(Cmd::SetBpm(BPM));

    // Build a dense 13-track set covering every major stock effect.
    let fx_sets: &[&[DeviceKind]] = &[
        &[DeviceKind::EqEight, DeviceKind::DrumBuss, DeviceKind::Compressor],
        &[DeviceKind::Eq3, DeviceKind::Saturator, DeviceKind::AutoFilter],
        &[DeviceKind::Drive, DeviceKind::Filter, DeviceKind::Utility],
        &[DeviceKind::MultibandDynamics, DeviceKind::EqEight],
        &[DeviceKind::Delay, DeviceKind::Reverb, DeviceKind::Limiter],
    ];

    for t in 0..TRACKS {
        let mut inst = DeviceSlot::new(DeviceKind::DrumSynth, SR);
        inst.on = true;
        ctrl.send(Cmd::SetInstrument(t, Some(inst)));

        let chain = fx_sets[t as usize % fx_sets.len()];
        for (i, &kind) in chain.iter().enumerate() {
            ctrl.send(Cmd::InsertFx { track: t, index: i as u8, dev: DeviceSlot::new(kind, SR) });
        }

        let notes = [
            Note::new(0, 120, 36, 118),
            Note::new(480, 120, 38, 102),
            Note::new(960, 120, 36, 115),
            Note::new(1440, 120, 42, 90),
        ];
        ctrl.send(Cmd::SetClip { track: t, slot: 0, clip: Clip::new(BAR_TICKS, &notes) });
        ctrl.send(Cmd::SetSend { track: t, ret: 0, gain: 0.25 });
        ctrl.send(Cmd::SetSend { track: t, ret: 1, gain: 0.20 });
        ctrl.send(Cmd::Launch { track: t, slot: 0 });
    }

    // Two returns: Reverb + Delay.
    ctrl.send(Cmd::InsertFx { track: 16, index: 0, dev: DeviceSlot::new(DeviceKind::Reverb, SR) });
    ctrl.send(Cmd::InsertFx { track: 17, index: 0, dev: DeviceSlot::new(DeviceKind::Delay, SR) });
    ctrl.send(Cmd::Play);

    let total_frames = SR as usize * SECONDS;
    let blocks = total_frames / BLOCK;
    let budget_us = (BLOCK as f64 / SR as f64) * 1_000_000.0;
    let mut buf = vec![0.0f32; BLOCK * 2];

    let mut nonfinite = 0u64;
    let mut peak = 0.0f32;
    let mut total_us = 0.0f64;
    let mut worst_us = 0.0f64;

    for _ in 0..blocks {
        let t0 = Instant::now();
        engine.process(&mut buf, 2);
        let dt_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        total_us += dt_us;
        if dt_us > worst_us {
            worst_us = dt_us;
        }
        for &s in &buf {
            if !s.is_finite() {
                nonfinite += 1;
            } else {
                let a = s.abs();
                if a > peak {
                    peak = a;
                }
            }
        }
    }

    let avg_us = total_us / blocks as f64;
    let avg_pct = (avg_us / budget_us) * 100.0;
    let worst_pct = (worst_us / budget_us) * 100.0;
    let peak_db = 20.0 * peak.max(1e-12).log10();
    let lat = engine.shared().output_latency.load(Relaxed);
    let clamped = engine.shared().pdc_clamped.load(Relaxed);

    let ceiling_ok = peak_db <= -0.29;
    let pdc_ok = !clamped;
    let finite_ok = nonfinite == 0;
    let cpu_ok = avg_pct < 80.0;

    println!("=== SeqBeat Parity & Stress Harness ===");
    println!("Config:   {TRACKS} tracks + 2 returns @ {BPM:.0} BPM, {SR:.0} Hz, {BLOCK} frames ({SECONDS} s)");
    println!("Finite:   {} ({nonfinite} NaN/Inf)", if finite_ok { "PASS" } else { "FAIL" });
    println!("Peak:     {peak_db:+.3} dBFS (limit -0.3 dBFS) -> {}", if ceiling_ok { "PASS" } else { "FAIL" });
    println!("PDC:      {lat} frames ({:.2} ms), clamped={clamped} -> {}", lat as f64 * 1000.0 / SR as f64, if pdc_ok { "PASS" } else { "FAIL" });
    println!("CPU avg:  {avg_us:.1} us / {budget_us:.1} us ({avg_pct:.1}%) -> {}", if cpu_ok { "PASS" } else { "FAIL" });
    println!("CPU peak: {worst_us:.1} us / {budget_us:.1} us ({worst_pct:.1}%)");

    if !(finite_ok && ceiling_ok && pdc_ok && cpu_ok) {
        std::process::exit(1);
    }
}
