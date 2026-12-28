//! Finding attacks for beats mode: every drum hit of a loop must be found on its frame
//! (within a millisecond), and nothing else: not a sustained pad, not a tremolo, not
//! low noise. The file may come in chunks of any size.

use std::f64::consts::TAU;

use seqbeat_engine::onsets::{LATE_S, Onsets};

const RATE: f64 = 44_100.0;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A drum loop: kicks, snares and hats at random gaps (0.1 to 0.4 s), over a pad at
/// -20 dB. Returns the file and the frame where each hit starts.
fn drum_loop(seconds: f64, seed: u64) -> (Vec<f32>, Vec<usize>) {
    let n = (seconds * RATE) as usize;
    let mut v: Vec<f64> = (0..n).map(|k| 0.1 * (TAU * 220.0 * k as f64 / RATE).sin()).collect();
    let mut rng = Rng(seed * 2 + 1);
    let mut at = Vec::new();
    let mut t = 0.3 * RATE;
    while t < n as f64 - RATE {
        let start = t as usize;
        at.push(start);
        let kind = (rng.next() * 3.0) as u32;
        for j in 0..(0.25 * RATE) as usize {
            let s = j as f64 / RATE;
            let x = match kind {
                // Kick: a sine falling from 120 to 50 Hz, a 1 ms attack, 120 ms decay.
                0 => {
                    let ph = TAU * (50.0 * s + 70.0 * 0.03 * (1.0 - (-s / 0.03).exp()));
                    0.8 * (s / 0.001).min(1.0) * (-s / 0.12).exp() * ph.sin()
                }
                // Snare: noise and a 180 Hz tone, 60 ms decay.
                1 => 0.5 * (-s / 0.06).exp() * ((rng.next() * 2.0 - 1.0) + 0.5 * (TAU * 180.0 * s).sin()),
                // Hat: noise, 25 ms decay.
                _ => 0.3 * (-s / 0.025).exp() * (rng.next() * 2.0 - 1.0),
            };
            if start + j < n {
                v[start + j] += x;
            }
        }
        t += (0.1 + 0.3 * rng.next()) * RATE;
    }
    (v.iter().map(|&x| x as f32).collect(), at)
}

fn find(v: &[f32], chunk: usize) -> Vec<f64> {
    let mut o = Onsets::new(RATE);
    for c in v.chunks(chunk) {
        o.push(c, c);
    }
    o.finish()
}

#[test]
fn every_drum_hit_is_found_on_its_frame_and_nothing_else() {
    // Placement error, after (late) and before (early) the true start.
    let (mut late, mut early) = (0.0f64, 0.0f64);
    let (mut hits, mut extra, mut missed) = (0, 0, 0);
    for seed in 1..=10 {
        let (v, at) = drum_loop(30.0, seed);
        let found = find(&v, 44_100);
        hits += at.len();
        for &a in &at {
            let t = a as f64 / RATE;
            match found.iter().copied().min_by(|x, y| (x - t).abs().total_cmp(&(y - t).abs())) {
                Some(f) if (f - t).abs() <= 0.01 => {
                    late = late.max(f - t);
                    early = early.max(t - f);
                }
                _ => missed += 1,
            }
        }
        extra += found.iter().filter(|&&f| at.iter().all(|&a| (f - a as f64 / RATE).abs() > 0.01)).count();
    }
    println!("{hits} hits: {missed} missed, {extra} extra, placed up to {:.3} ms late and {:.3} ms early", late * 1000.0, early * 1000.0);
    assert_eq!((missed, extra), (0, 0));
    assert!(late <= LATE_S, "a hit placed {:.3} ms late", late * 1000.0);
    assert!(early <= 0.002, "a hit placed {:.3} ms early", early * 1000.0);
}

#[test]
fn a_pad_with_tremolo_and_low_noise_have_no_attacks() {
    let n = (20.0 * RATE) as usize;
    // 6 dB of tremolo at 4 Hz on a chord.
    let pad: Vec<f32> = (0..n)
        .map(|k| {
            let s = k as f64 / RATE;
            let g = 10f64.powf(-3.0 / 20.0 * (1.0 + (TAU * 4.0 * s).sin()));
            (0.3 * g * ((TAU * 220.0 * s).sin() + (TAU * 277.2 * s).sin() + (TAU * 329.6 * s).sin()) / 3.0) as f32
        })
        .collect();
    let found = find(&pad, 4_096);
    println!("tremolo pad: {} attacks", found.len());
    assert!(found.is_empty(), "{found:?}");
    let mut rng = Rng(7);
    let noise: Vec<f32> = (0..n).map(|_| (0.000316 * (rng.next() * 2.0 - 1.0)) as f32).collect();
    let found = find(&noise, 4_096);
    println!("-70 dB noise: {} attacks", found.len());
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn chunks_of_any_size_find_the_same_attacks() {
    let (v, _) = drum_loop(20.0, 9);
    let whole = find(&v, v.len());
    for chunk in [1, 63, 1_000, 16_384] {
        assert_eq!(find(&v, chunk), whole, "chunks of {chunk}");
    }
    assert!(!whole.is_empty());
}
