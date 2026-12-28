//! Time-stretching for audio clips in Complex mode: a phase vocoder that changes how
//! long the file lasts without changing its pitch.
//!
//! The file is cut into overlapping frames of [`N`] frames (Hann window), each moved by
//! the analysis hop: [`hop`] times the local speed of the clip against its file. Each
//! frame is turned into its spectrum, every peak of the spectrum gets the phase it
//! would have reached after one synthesis hop at its own frequency, and the bins around
//! a peak keep their phase relative to it (identity phase locking, Laroche and Dolson
//! 1999). The frames are then added back one synthesis hop apart, weighted so that a
//! frame that is not changed comes back exactly.
//!
//! Stereo: the phases are worked out on the sum of the two channels and the same
//! rotation is applied to both, so the image and the mono sum stay those of the file.
//!
//! At an attack of the file (found off the audio thread) the frame is placed so that
//! the attack lands where the clip's warp puts it, and its phases start again from the
//! file's own; the frames before it stop where it is heard and the frames after it
//! start there, so it is played once, by that frame, instead of being smeared by phases
//! carried over from before. Next to each attack this leaves an error of its own (in the
//! tests up to about 40 ms on each side, see the README).
//!
//! The input is the file as the clip plays it: across a loop point the frames read the
//! end of the loop followed by its start, faded like the direct path fades. Frames are
//! made ahead of the output, from the file, so the stretch adds no latency.
//!
//! Everything is allocated in [`Stretcher::new`]; the audio thread only reuses it.

use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

/// Frame length in file frames.
pub const N: usize = 4096;

/// Synthesis hop of a frame of `n` frames: four frames overlap.
pub const fn hop(n: usize) -> usize {
    n / 4
}

/// Frames over which a frame that stops before an attack fades out.
const GATE: usize = 32;

/// Where the clip is in its file at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct At {
    /// File frame.
    pub pos: f64,
    /// File frames per output frame.
    pub speed: f64,
    /// How many times the clip has gone back to its loop start.
    pub lap: u64,
}

/// The loop of the clip in file frames: it plays to `end`, then goes back to `start`
/// unless `looping` is false; the direct path fades over `fade` file frames before it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seam {
    pub start: f64,
    pub end: f64,
    pub looping: bool,
    pub fade: f64,
}

/// Reads file frames for the analysis.
pub trait Input {
    /// Copies file frames `k..k + l.len()` into `l` and `r`, zeros outside the file.
    /// Returns false if frames inside the file are not available yet.
    fn fill(&mut self, k: i64, l: &mut [f32], r: &mut [f32]) -> bool;
}

/// What one clip on the track needs to be stretched.
pub struct Clip<'a, F: Fn(f64) -> Option<At>> {
    /// Where the clip is, `t` ticks after its launch.
    pub at: F,
    pub seam: Seam,
    /// Attacks of the file, in seconds, ascending.
    pub attacks: &'a [f64],
    /// File frames per second of the data read.
    pub rate: f64,
    /// File frames per output frame at the file's own speed.
    pub native: f64,
}

#[derive(Clone, Copy)]
struct Frame {
    start: i64,
    center: f64,
    lap: u64,
}

/// The stretch state of one track.
pub struct Stretcher {
    n: usize,
    hs: usize,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    win: Box<[f32]>,
    in_l: Box<[f32]>,
    in_r: Box<[f32]>,
    sp_l: Box<[Complex<f32>]>,
    sp_r: Box<[Complex<f32>]>,
    scratch: Box<[Complex<f32>]>,
    refs: Box<[Complex<f32>]>,
    refs_prev: Box<[Complex<f32>]>,
    rot: Box<[f64]>,
    rot_prev: Box<[f64]>,
    mag: Box<[f32]>,
    peaks: Box<[u32]>,
    ring_l: Box<[f32]>,
    ring_r: Box<[f32]>,
    ring_w: Box<[f32]>,
    mask: i64,
    // Timeline: output frame `j` since the reset; tick `t_ref` was output frame `j_ref`.
    active: bool,
    key: (u16, usize),
    j: u64,
    j_ref: f64,
    t_ref: f64,
    tps: f64,
    next_t: f64,
    /// Next frame to make, and the output position (in ring frames) below which every
    /// frame has been added and normalized.
    k: i64,
    ready: i64,
    /// Ring frames from here on have been zeroed for the frames still to come.
    clean_to: i64,
    prev: Option<Frame>,
    reset: bool,
    /// The last attack a frame started its phases at: file frame, ring position where
    /// it is heard, lap.
    heard: Option<(f64, f64, u64)>,
    /// Ring position where the last frame's audio ends.
    end: f64,
    /// Frames made, and those of them whose phases started again.
    pub frames: u64,
    pub resets: u64,
}

/// Wraps a phase into (-pi, pi].
#[inline]
fn princarg(x: f64) -> f64 {
    x - TAU * ((x + PI) / TAU).floor()
}

impl Stretcher {
    /// A stretcher with frames of `n` file frames (a power of two from 256 to 8192).
    pub fn new(n: usize, planner: &mut RealFftPlanner<f32>) -> Stretcher {
        let n = n.clamp(256, 8192).next_power_of_two();
        let hs = hop(n);
        let fwd = planner.plan_fft_forward(n);
        let inv = planner.plan_fft_inverse(n);
        let bins = n / 2 + 1;
        let scratch = fwd.get_scratch_len().max(inv.get_scratch_len());
        let ring = (2 * n + 2 * crate::interp::REACH + hs).next_power_of_two();
        let z = Complex::new(0.0f32, 0.0);
        Stretcher {
            n,
            hs,
            fwd,
            inv,
            win: (0..n).map(|i| (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()) as f32).collect(),
            in_l: vec![0.0; n].into(),
            in_r: vec![0.0; n].into(),
            sp_l: vec![z; bins].into(),
            sp_r: vec![z; bins].into(),
            scratch: vec![z; scratch].into(),
            refs: vec![z; bins].into(),
            refs_prev: vec![z; bins].into(),
            rot: vec![0.0; bins].into(),
            rot_prev: vec![0.0; bins].into(),
            mag: vec![0.0; bins].into(),
            peaks: vec![0; bins].into(),
            ring_l: vec![0.0; ring].into(),
            ring_r: vec![0.0; ring].into(),
            ring_w: vec![0.0; ring].into(),
            mask: ring as i64 - 1,
            active: false,
            key: (0, 0),
            j: 0,
            j_ref: 0.0,
            t_ref: 0.0,
            tps: 0.0,
            next_t: 0.0,
            k: 0,
            ready: 0,
            clean_to: 0,
            prev: None,
            reset: true,
            heard: None,
            end: f64::NEG_INFINITY,
            frames: 0,
            resets: 0,
        }
    }

    /// Frame length.
    pub fn frame_len(&self) -> usize {
        self.n
    }

    /// Forgets the clip: the next one starts from scratch.
    pub fn stop(&mut self) {
        self.active = false;
    }

    /// Starts a run of output frames of clip `key`, whose first frame is `t0` ticks after
    /// the clip's launch, at `tps` ticks per output frame. A clip that does not carry on
    /// from where the last run ended starts again from scratch.
    pub fn begin(&mut self, key: (u16, usize), t0: f64, tps: f64) {
        if !self.active || key != self.key || (t0 - self.next_t).abs() > 1e-3 {
            self.active = true;
            self.key = key;
            self.j = 0;
            self.k = 0;
            let half = (self.n / 2) as i64;
            self.ready = -half;
            self.clean_to = -half;
            self.prev = None;
            self.end = f64::NEG_INFINITY;
            self.reset = true;
            self.heard = None;
        }
        self.j_ref = self.j as f64;
        self.t_ref = t0;
        self.tps = tps;
        self.next_t = t0;
    }

    /// Ticks after the launch at ring position `c` (ring frames are file frames at the
    /// file's own speed, `native` per output frame).
    #[inline]
    fn tick_at(&self, c: f64, native: f64) -> f64 {
        self.t_ref + (c / native - self.j_ref) * self.tps
    }

    /// The first file frame the next frame will read, for the stream window.
    pub fn anchor<F: Fn(f64) -> Option<At>>(&self, clip: &Clip<F>) -> Option<f64> {
        let c = (self.k * self.hs as i64) as f64;
        let a = (clip.at)(self.tick_at(c, clip.native))?;
        let first = a.pos.round() - (self.n / 2) as f64;
        let s = &clip.seam;
        let len = s.end.round() - s.start.round();
        if s.looping && len >= 1.0 && a.lap > 0 && first < s.start.round() {
            return Some(s.start.round() + (first - s.start.round()).rem_euclid(len));
        }
        Some(first)
    }

    /// The next output frame of the clip, and whether the file was not there for it.
    #[inline]
    pub fn next<F: Fn(f64) -> Option<At>, I: Input>(&mut self, clip: &Clip<F>, input: &mut I) -> ((f32, f32), bool) {
        let native = clip.native;
        let y = self.j as f64 * native;
        let whole = (native - 1.0).abs() < 1e-12;
        let need = if whole { self.j as i64 + 1 } else { y.floor() as i64 + crate::interp::REACH as i64 + 2 };
        let mut missed = false;
        while self.ready < need {
            missed |= !self.frame(clip, input);
        }
        self.j += 1;
        self.next_t = self.t_ref + (self.j as f64 - self.j_ref) * self.tps;
        let m = self.mask;
        if whole {
            let i = (self.j as i64 - 1) & m;
            return ((self.ring_l[i as usize], self.ring_r[i as usize]), missed);
        }
        let (first, taps, s) = crate::interp::taps(y, native);
        let mut bl = [0.0f32; crate::interp::MAX_TAPS];
        let mut br = [0.0f32; crate::interp::MAX_TAPS];
        for q in 0..taps {
            let i = ((first + q as i64) & m) as usize;
            bl[q] = self.ring_l[i];
            br[q] = self.ring_r[i];
        }
        (crate::interp::sum(y, first, s, &bl[..taps], &br[..taps]), missed)
    }

    /// Makes the next frame and adds it to the ring. Returns false if the file was not
    /// there for it (the frame is then left silent).
    fn frame<F: Fn(f64) -> Option<At>, I: Input>(&mut self, clip: &Clip<F>, input: &mut I) -> bool {
        let (n, hs) = (self.n, self.hs as i64);
        let half = (n / 2) as i64;
        let c = self.k * hs;
        // Zero what this frame is the first to reach.
        let m = self.mask;
        while self.clean_to < c + half {
            let i = (self.clean_to & m) as usize;
            self.ring_l[i] = 0.0;
            self.ring_r[i] = 0.0;
            self.ring_w[i] = 0.0;
            self.clean_to += 1;
        }
        let ok = match (clip.at)(self.tick_at(c as f64, clip.native)) {
            Some(a) => self.analyze(clip, a, c, input),
            None => {
                self.prev = None;
                self.end = f64::NEG_INFINITY;
                self.reset = true;
                true
            }
        };
        // What no later frame reaches is final: normalize it by the window weight.
        let done = (self.k + 1) * hs - half;
        for v in self.ready..done {
            let i = (v & m) as usize;
            let w = self.ring_w[i];
            let g = if w > 1e-6 { 1.0 / w } else { 0.0 };
            self.ring_l[i] *= g;
            self.ring_r[i] *= g;
        }
        self.ready = done;
        self.k += 1;
        ok
    }

    fn analyze<F: Fn(f64) -> Option<At>, I: Input>(&mut self, clip: &Clip<F>, a: At, c: i64, input: &mut I) -> bool {
        let n = self.n;
        let half = (n / 2) as i64;
        let r = (a.speed / clip.native).max(1e-6);
        let mut p = a.pos;
        let mut reset = self.reset;
        let mut onset = None;
        // An attack since the last frame: place this frame so that the attack lands
        // where the warp puts it, and start its phases again.
        if let Some(pv) = self.prev
            && pv.lap == a.lap
            && !reset
        {
            let i = clip.attacks.partition_point(|&x| x * clip.rate <= pv.center);
            if let Some(&sec) = clip.attacks.get(i)
                && sec * clip.rate <= p
            {
                let at = sec * clip.rate;
                p = at + (p - at) / r;
                reset = true;
                onset = Some(at);
            }
        }
        let start = p.round() as i64 - half;
        let s = &clip.seam;
        let (ls, le) = (s.start.round() as i64, s.end.round() as i64);
        let looping = s.looping && le > ls;
        // How far this frame is from the last one in the file as the clip plays it.
        let d = match self.prev {
            Some(pv) if pv.lap == a.lap => start - pv.start,
            Some(pv) if looping && a.lap == pv.lap + 1 => start - pv.start + (le - ls),
            _ => 0,
        };
        if d <= 0 {
            reset = true;
        }
        if !self.read(input, start, a.lap, ls, le, looping, s.fade) {
            self.prev = None;
            self.end = f64::NEG_INFINITY;
            self.reset = true;
            return false;
        }
        // The next attack, if this frame reaches it: the frame stops where the attack
        // will be heard, so only the frame that starts its phases there plays it.
        let next = clip.attacks.partition_point(|&x| x * clip.rate <= p);
        let cut = match clip.attacks.get(next) {
            Some(&sec) if sec * clip.rate < (start + n as i64) as f64 && (!looping || sec * clip.rate < le as f64) => {
                let at = sec * clip.rate;
                let heard = (at - p) / r + half as f64;
                (at - start as f64).min(heard).clamp(0.0, n as f64) as usize
            }
            _ => n,
        };
        // A frame after the one that played the last attack starts after it, so it does
        // not smear the attack back before where it is heard.
        if let Some(at) = onset {
            self.heard = Some((at, c as f64 - (a.pos - at) / r, a.lap));
        }
        let from = match (onset, self.heard) {
            // The frame that plays the attack starts where the last frame stopped (before
            // the attack is heard when the clip is slower than its file), crossfading
            // over the gate: the phases before and after the attack never mix.
            (Some(_), Some((_, heard, _))) => {
                let o = self.end.min(heard) - (c - half) as f64 - GATE as f64;
                (o.ceil().max(0.0) as usize).min(n)
            }
            (None, Some((at, heard, lap))) if lap == a.lap && at > start as f64 => {
                let o = (at - start as f64).max(heard - (c - half) as f64);
                (o.ceil().max(0.0) as usize).min(n)
            }
            _ => 0,
        };
        let cut = cut.max(from);
        self.end = (c - half) as f64 + cut as f64;
        for i in 0..n {
            let g = self.win[i] * Self::gate(i, from, cut);
            self.in_l[i] *= g;
            self.in_r[i] *= g;
        }
        let _ = self.fwd.process_with_scratch(&mut self.in_l, &mut self.sp_l, &mut self.scratch);
        let _ = self.fwd.process_with_scratch(&mut self.in_r, &mut self.sp_r, &mut self.scratch);
        let bins = n / 2 + 1;
        let mut top = 0.0f32;
        for b in 0..bins {
            let (x, y) = (self.sp_l[b], self.sp_r[b]);
            let e = x.norm_sqr() + y.norm_sqr();
            let sum = x + y;
            // The sum carries the phase, unless the channels cancel there.
            self.refs[b] = if sum.norm_sqr() >= 0.1 * e {
                sum
            } else if x.norm_sqr() >= y.norm_sqr() {
                x
            } else {
                y
            };
            self.mag[b] = e;
            top = top.max(e);
        }
        if reset {
            self.rot.fill(0.0);
            self.resets += 1;
        } else {
            self.lock(d as f64, top);
        }

        // Rotate both channels by the same angle per bin.
        let mut b = 0;
        while b < bins {
            let rot = self.rot[b];
            let mut e = b + 1;
            while e < bins && self.rot[e] == rot {
                e += 1;
            }
            let u = Complex::new(rot.cos() as f32, rot.sin() as f32);
            for q in b..e {
                self.sp_l[q] *= u;
                self.sp_r[q] *= u;
            }
            b = e;
        }
        self.sp_l[0].im = 0.0;
        self.sp_r[0].im = 0.0;
        self.sp_l[bins - 1].im = 0.0;
        self.sp_r[bins - 1].im = 0.0;
        let _ = self.inv.process_with_scratch(&mut self.sp_l, &mut self.in_l, &mut self.scratch);
        let _ = self.inv.process_with_scratch(&mut self.sp_r, &mut self.in_r, &mut self.scratch);
        let g = 1.0 / n as f32;
        let m = self.mask;
        for i in 0..n {
            let q = ((c - half + i as i64) & m) as usize;
            let w = self.win[i] * Self::gate(i, from, cut);
            self.ring_l[q] += self.in_l[i] * w * g;
            self.ring_r[q] += self.in_r[i] * w * g;
            self.ring_w[q] += w * w;
        }
        std::mem::swap(&mut self.refs, &mut self.refs_prev);
        std::mem::swap(&mut self.rot, &mut self.rot_prev);
        self.prev = Some(Frame { start, center: p, lap: a.lap });
        self.reset = false;
        self.frames += 1;
        true
    }

    /// Gain of frame sample `i` for a frame that plays samples `from..cut`, with short
    /// ramps at both ends.
    #[inline]
    fn gate(i: usize, from: usize, cut: usize) -> f32 {
        if i >= cut || i < from {
            0.0
        } else {
            let up = if from > 0 { ((i - from + 1) as f32 / GATE as f32).min(1.0) } else { 1.0 };
            let down = ((cut - i) as f32 / GATE as f32).min(1.0);
            up.min(down)
        }
    }

    /// Phase locking: the rotation of every bin for a frame `d` file frames after the
    /// last one, `top` the largest bin energy.
    fn lock(&mut self, d: f64, top: f32) {
        let n = self.n;
        let bins = n / 2 + 1;
        let hs = self.hs as f64;
        let floor = top * 1e-10;
        let mut count = 0;
        for b in 2..bins - 2 {
            let e = self.mag[b];
            if e > floor && e > self.mag[b - 1] && e >= self.mag[b + 1] && e > self.mag[b - 2] && e >= self.mag[b + 2] {
                self.peaks[count] = b as u32;
                count += 1;
            }
        }
        if count == 0 {
            self.rot.fill(0.0);
            return;
        }
        let mut lo = 0;
        for i in 0..count {
            let p = self.peaks[i] as usize;
            // The peak's frequency, from the spectrum shape, then made exact by the
            // phase it moved by since the last frame.
            let (a, bb, cc) = ((self.mag[p - 1] as f64 + 1e-30).ln(), (self.mag[p] as f64 + 1e-30).ln(), (self.mag[p + 1] as f64 + 1e-30).ln());
            let den = a - 2.0 * bb + cc;
            let delta = if den.abs() > 1e-12 { (0.5 * (a - cc) / den).clamp(-0.5, 0.5) } else { 0.0 };
            let w_est = TAU * (p as f64 + delta) / n as f64;
            let phi = (self.refs[p].im as f64).atan2(self.refs[p].re as f64);
            let phi_prev = (self.refs_prev[p].im as f64).atan2(self.refs_prev[p].re as f64);
            let w = w_est + princarg(phi - phi_prev - w_est * d) / d;
            let rot = princarg(phi_prev + self.rot_prev[p] + w * hs - phi);
            // The bins up to halfway to the next peak turn with it.
            let hi = if i + 1 < count { (p + self.peaks[i + 1] as usize).div_ceil(2) } else { bins };
            self.rot[lo..hi].fill(rot);
            lo = hi;
        }
    }

    /// Reads the frame starting at file frame `start` on loop lap `lap` into the input
    /// buffers, as the clip plays it.
    #[allow(clippy::too_many_arguments)]
    fn read<I: Input>(&mut self, input: &mut I, start: i64, lap: u64, ls: i64, le: i64, looping: bool, fade: f64) -> bool {
        let n = self.n;
        let len = le - ls;
        let mut i = 0usize;
        while i < n {
            let f = start + i as i64;
            let (g, run, zero) = if looping && ((lap > 0 && f < ls) || f >= le) {
                let g = ls + (f - ls).rem_euclid(len);
                (g, le - g, false)
            } else if !looping && f >= le && le > 0 {
                (f, i64::MAX, true)
            } else if looping {
                (f, le - f, false)
            } else {
                (f, i64::MAX, false)
            };
            let run = (run.max(1) as usize).min(n - i);
            let (l, r) = (&mut self.in_l[i..i + run], &mut self.in_r[i..i + run]);
            if zero {
                l.fill(0.0);
                r.fill(0.0);
            } else {
                if !input.fill(g, l, r) {
                    return false;
                }
                if looping && fade >= 1.0 {
                    // The fade the direct path makes before the loop goes back.
                    let from = le as f64 - fade;
                    for q in 0..run {
                        let x = (g + q as i64) as f64;
                        if x >= from {
                            let k = ((le as f64 - x) / fade) as f32;
                            l[q] *= k;
                            r[q] *= k;
                        }
                    }
                }
            }
            i += run;
        }
        true
    }
}
