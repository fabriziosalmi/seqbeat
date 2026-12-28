//! Finding the attacks in a file, for beats mode: where each slice starts.
//!
//! The file is fed in chunks of any size (the app runs this inside its background scan
//! of a long file) and only a second or so of it is kept. Energy is measured in windows
//! of [`WIN`] frames every [`HOP`] frames, on the signal and on its first difference
//! (which weighs the highs, where hats and snares rise). An attack is where either
//! rises by [`RISE_DB`] or more over the mean of the [`BEFORE`] windows before it (one
//! window alone dips where the notes of a chord cancel), more than anywhere within
//! [`SPREAD_S`], at least [`GAP_S`] after the previous attack, and above [`FLOOR_DB`].
//! Its frame is the first one, on the signal that rose, that reaches a tenth of the
//! window's peak and three times the level before it.

use std::collections::VecDeque;

/// Energy window, in frames.
pub const WIN: usize = 256;
/// Windows before an attack that its rise is measured against.
pub const BEFORE: usize = 4;
/// Frames between two windows.
pub const HOP: usize = 64;
/// Rise over the window before that counts as an attack.
pub const RISE_DB: f64 = 7.0;
/// An attack is the largest rise within this many seconds on either side.
pub const SPREAD_S: f64 = 0.03;
/// Shortest time between two attacks.
pub const GAP_S: f64 = 0.05;
/// Mean-square level below which nothing counts as an attack.
pub const FLOOR_DB: f64 = -50.0;
/// Most an attack is placed after it really starts (a slow rise is found partway up):
/// a slice should start at least this long, plus its crossfade, before the attack.
pub const LATE_S: f64 = 0.0015;

const SPAN: usize = WIN / HOP;
/// Frames of the file kept for placing an attack on its frame.
const KEEP: usize = 1 << 16;

pub struct Onsets {
    rate: f64,
    /// The last frames fed (the signal and its first difference), and the index of the
    /// first one.
    mono: VecDeque<(f32, f32)>,
    base: usize,
    total: usize,
    last: f32,
    /// Energy of each hop so far: of the signal and of its first difference.
    acc: (f64, f64),
    hops: Vec<(f64, f64)>,
    /// Rise of the window starting at each hop over the windows before it, and whether
    /// it was the difference that rose.
    rise: Vec<(f64, bool)>,
    decided: usize,
    found: Vec<f64>,
    last_at: Option<usize>,
}

impl Onsets {
    pub fn new(rate: f64) -> Onsets {
        Onsets {
            rate: if rate.is_finite() && rate > 0.0 { rate } else { 48_000.0 },
            mono: VecDeque::with_capacity(KEEP + 4096),
            base: 0,
            total: 0,
            last: 0.0,
            acc: (0.0, 0.0),
            hops: Vec::new(),
            rise: Vec::new(),
            decided: 0,
            found: Vec::new(),
            last_at: None,
        }
    }

    /// Feeds the next frames: `r` empty (or of another length) for a mono file.
    pub fn push(&mut self, l: &[f32], r: &[f32]) {
        let stereo = r.len() == l.len();
        for (i, &a) in l.iter().enumerate() {
            let x = if stereo { (a + r[i]) * 0.5 } else { a };
            let x = if x.is_finite() { x } else { 0.0 };
            let d = x - self.last;
            self.last = x;
            self.acc.0 += (x as f64) * (x as f64);
            self.acc.1 += (d as f64) * (d as f64);
            self.mono.push_back((x, d));
            self.total += 1;
            if self.total.is_multiple_of(HOP) {
                self.hops.push(self.acc);
                self.acc = (0.0, 0.0);
                self.add_rise();
                self.decide(false);
                while self.mono.len() > KEEP {
                    self.mono.pop_front();
                    self.base += 1;
                }
            }
        }
    }

    /// The attacks, in seconds from the file start, once the whole file has been fed.
    pub fn finish(mut self) -> Vec<f64> {
        self.decide(true);
        self.found
    }

    /// Rise of the newest window that has a full window before it.
    fn add_rise(&mut self) {
        let h = self.hops.len();
        if h < (BEFORE + 1) * SPAN {
            return;
        }
        let n = h - SPAN; // window n covers hops n..n + SPAN
        let sum = |a: usize, k: usize| self.hops[a..a + k].iter().fold((0.0, 0.0), |s, e| (s.0 + e.0, s.1 + e.1));
        let now = sum(n, SPAN);
        let before = sum(n - BEFORE * SPAN, BEFORE * SPAN);
        let before = (before.0 / BEFORE as f64, before.1 / BEFORE as f64);
        let floor = WIN as f64 * 10f64.powf(FLOOR_DB / 10.0);
        let db = |a: f64, b: f64| 10.0 * ((a + floor * 0.01) / (b + floor * 0.01)).log10();
        let (full, high) = (db(now.0, before.0), db(now.1, before.1));
        let r = if now.0 < floor { (0.0, false) } else { (full.max(high), high > full) };
        while self.rise.len() < n {
            self.rise.push((0.0, false));
        }
        self.rise.push(r);
    }

    fn decide(&mut self, all: bool) {
        let spread = (SPREAD_S * self.rate / HOP as f64).ceil() as usize;
        let gap = (GAP_S * self.rate) as usize;
        let ready = if all { self.rise.len() } else { self.rise.len().saturating_sub(spread) };
        while self.decided < ready {
            let n = self.decided;
            self.decided += 1;
            let (r, high) = self.rise[n];
            if r < RISE_DB {
                continue;
            }
            let lo = n.saturating_sub(spread);
            let hi = (n + spread + 1).min(self.rise.len());
            // The largest rise around; the earliest of equal ones.
            if (lo..n).any(|m| self.rise[m].0 >= r) || (n + 1..hi).any(|m| self.rise[m].0 > r) {
                continue;
            }
            let at = self.place(n, high);
            if self.last_at.is_some_and(|p| at < p + gap) {
                continue;
            }
            self.last_at = Some(at);
            self.found.push(at as f64 / self.rate);
        }
    }

    /// The frame where the attack found at window `n` starts, on the signal or (`high`)
    /// on its difference.
    fn place(&self, n: usize, high: bool) -> usize {
        let start = n * HOP;
        let get = |k: usize| {
            if k >= self.base && k - self.base < self.mono.len() {
                let (x, d) = self.mono[k - self.base];
                if high { d.abs() } else { x.abs() }
            } else {
                0.0
            }
        };
        let peak = (start..start + WIN).map(get).fold(0.0f32, f32::max);
        let from = start.saturating_sub(2 * HOP);
        let before = from.saturating_sub(WIN);
        let rms = ((before..from).map(|k| get(k) * get(k)).sum::<f32>() / (from - before).max(1) as f32).sqrt();
        let thr = (0.1 * peak).max(3.0 * rms);
        (from..start + WIN).find(|&k| get(k) >= thr).unwrap_or(start)
    }
}
