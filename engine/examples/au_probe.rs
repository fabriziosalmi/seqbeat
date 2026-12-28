//! Loads an installed Audio Unit into the engine offline and measures what it does.
//!
//!   cargo run --release --example au_probe -- [type subtype manufacturer] [out.wav]
//!
//! Defaults to OldSchoolBox (aumu Osb0 Fblb). Prints peak levels with the transport
//! stopped, playing, and playing a kick clip on MIDI channel 10, plus kick onset times.

use seqbeat_engine::devices::au::{AudioComponentDescription, AuPlugin};
use seqbeat_engine::{Cmd, DeviceSlot, Note, PPQ, STEP_TICKS, create, wav};

fn cc(s: &str) -> u32 {
    let b = s.as_bytes();
    assert_eq!(b.len(), 4, "four-character code expected: {s}");
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

/// Transients: 32-sample RMS windows whose level jumps by 12 dB or more over the
/// previous window and exceeds -40 dBFS. Onsets closer than 40 ms are merged.
fn onsets(buf: &[f32], sr: f32) -> Vec<usize> {
    let w = 32;
    let frames = buf.len() / 2;
    let mut prev = 0f32;
    let mut out: Vec<usize> = Vec::new();
    let thr = 10f32.powf(-40.0 / 20.0);
    for i in 0..frames / w {
        let mut acc = 0f32;
        for f in i * w..(i + 1) * w {
            acc += buf[2 * f] * buf[2 * f] + buf[2 * f + 1] * buf[2 * f + 1];
        }
        let rms = (acc / (2 * w) as f32).sqrt();
        if rms > thr && rms > prev * 4.0 {
            // Refine to the first sample above half the window peak.
            let start = i * w;
            let pk = (start..start + w).map(|f| buf[2 * f].abs().max(buf[2 * f + 1].abs())).fold(0f32, f32::max);
            let at = (start.saturating_sub(w)..start + w).find(|&f| buf[2 * f].abs().max(buf[2 * f + 1].abs()) > pk * 0.5).unwrap_or(start);
            if out.last().is_none_or(|&l| at - l > (0.04 * sr) as usize) {
                out.push(at);
            }
        }
        prev = rms;
    }
    out
}

fn report_grid(buf: &[f32], sr: f32, spb: usize) {
    let on = onsets(buf, sr);
    let step = spb / 4;
    let mut worst = 0i64;
    for &o in &on {
        let nearest = ((o as f64 / step as f64).round() as i64) * step as i64;
        worst = worst.max((o as i64 - nearest).abs());
    }
    let shown: Vec<String> = on.iter().take(16).map(|&o| {
        let st = o as f64 / step as f64;
        format!("{:.3}", st)
    }).collect();
    println!("    {} onsets; positions in 16th steps: {}", on.len(), shown.join(" "));
    println!("    worst distance from the 16th grid: {} samples ({:.3} ms)", worst, worst as f32 / sr * 1000.0);
}

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0f32, |m, x| m.max(x.abs()))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (t, s, m) = if args.len() >= 3 { (cc(&args[0]), cc(&args[1]), cc(&args[2])) } else { (cc("aumu"), cc("Osb0"), cc("Fblb")) };
    let out = args.get(3).cloned().unwrap_or_else(|| "au_probe.wav".into());
    let sr = 48_000.0f32;
    let bpm = 128.0f32;
    let block = 128;

    let (mut e, mut c) = create(sr);
    let t0 = std::time::Instant::now();
    let plugin = AuPlugin::open(AudioComponentDescription { component_type: t, sub_type: s, manufacturer: m, flags: 0, flags_mask: 0 }, sr)
        .unwrap_or_else(|err| panic!("open failed: {err}"));
    println!("opened in {:.0} ms, instrument={}", t0.elapsed().as_secs_f64() * 1000.0, plugin.is_instrument());
    let inst = plugin.is_instrument();
    c.send(Cmd::SetInstrument(0, Some(DeviceSlot::plugin(Box::new(plugin), inst))));
    c.send(Cmd::SetBpm(bpm));

    let mut all = Vec::new();
    let run = |e: &mut seqbeat_engine::Engine, frames: usize| -> Vec<f32> {
        let mut buf = vec![0.0f32; frames * 2];
        let t0 = std::time::Instant::now();
        for ch in buf.chunks_mut(block * 2) {
            e.process(ch, 2);
        }
        let secs = frames as f64 / sr as f64;
        println!("    rendered {:.2} s of audio in {:.1} ms ({:.2}% of real time)", secs, t0.elapsed().as_secs_f64() * 1000.0, t0.elapsed().as_secs_f64() / secs * 100.0);
        buf
    };

    let samples_per_beat = (sr * 60.0 / bpm) as usize;
    let bar = samples_per_beat * 4;

    println!("A) transport stopped, 1 s");
    let a = run(&mut e, sr as usize);
    println!("    peak {:.1} dBFS", db(peak(&a)));
    all.extend_from_slice(&a);

    println!("B) playing, 4 bars, no clip");
    c.send(Cmd::Play);
    let b = run(&mut e, bar * 4);
    for (i, chunk) in b.chunks(bar * 2).enumerate() {
        println!("    bar {} peak {:.1} dBFS", i + 1, db(peak(chunk)));
    }
    report_grid(&b, sr, samples_per_beat);
    all.extend_from_slice(&b);
    c.send(Cmd::Stop);
    c.send(Cmd::Stop);
    run(&mut e, sr as usize / 2);

    println!("C) kick clip on channel 10, quarter notes, 2 bars");
    let notes: Vec<Note> = (0..4).map(|q| Note::new(q * PPQ, STEP_TICKS, 36, 120)).collect();
    c.send(Cmd::SetMidiChannel(0, 9));
    c.send(Cmd::SetClip { track: 0, slot: 0, clip: seqbeat_engine::Clip::new(4 * PPQ, &notes) });
    c.send(Cmd::Launch { track: 0, slot: 0 });
    let k = run(&mut e, bar * 2);
    println!("    peak {:.1} dBFS", db(peak(&k)));
    report_grid(&k, sr, samples_per_beat);
    all.extend_from_slice(&k);

    println!("D) exact MIDI timing: kicks at tick 0 and at step 37 (+97 ticks) of a 4-bar clip");
    c.send(Cmd::Stop);
    c.send(Cmd::Stop);
    run(&mut e, sr as usize * 2);
    let late = 37 * STEP_TICKS + 97;
    let notes = [Note::new(0, STEP_TICKS, 36, 120), Note::new(late, STEP_TICKS, 36, 120)];
    c.send(Cmd::SetClip { track: 0, slot: 1, clip: seqbeat_engine::Clip::new(16 * 4 * STEP_TICKS, &notes) });
    c.send(Cmd::Launch { track: 0, slot: 1 });
    let d = run(&mut e, bar * 3);
    let spt = sr as f64 * 60.0 / bpm as f64 / PPQ as f64;
    let thr = 10f32.powf(-60.0 / 20.0);
    for &tick in &[0u32, late] {
        let expect = (tick as f64 * spt).ceil() as usize;
        let from = expect.saturating_sub(2000);
        let got = (from..expect + 4000).find(|&f| d[2 * f].abs().max(d[2 * f + 1].abs()) > thr);
        match got {
            Some(g) => println!("    tick {tick}: expected frame {expect}, first sample above -60 dBFS at {g} ({:+} samples)", g as i64 - expect as i64),
            None => println!("    tick {tick}: nothing above -60 dBFS near frame {expect}"),
        }
    }
    all.extend_from_slice(&d);
    wav::write_wav_16(&out, sr as u32, &all).expect("write wav");
    println!("wrote {out}");
    c.send(Cmd::ResetAll);
    run(&mut e, block);
    c.collect();
}
