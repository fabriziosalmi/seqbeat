//! Plugin delay compensation: every path to the master arrives at the same time.
//!
//! A device that needs to see ahead (a lookahead limiter, a linear-phase filter, a pitch
//! shifter) outputs its audio late and says by how much ([`crate::device::Device::latency`]).
//! A track's latency is the sum over its switched-on instrument and effects; a return's
//! over its effects. With T the largest track latency and R the largest return latency:
//!
//! - each track's output is delayed by T minus its own latency, so the tracks line up with
//!   each other, and its sends leave from there, so every return hears them aligned;
//! - each return's output is delayed by R minus its own latency;
//! - each track's direct path to the master is delayed by R more, to meet the returns.
//!
//! Everything then reaches the master T + R late; the master's chain and limiter add their
//! own latency on top, the same for everything. A delay over [`PDC_MAX`] is cut to it and
//! flagged. A change of latency moves the delays at once (a short jump in the sound).

use crate::engine::{BLOCK, MAX_RETURNS, MAX_TRACKS};

/// The longest delay a path can get, in frames (341 ms at 48 kHz).
pub const PDC_MAX: usize = 16_384;
const RING: usize = PDC_MAX + BLOCK;

/// A stereo delay line read at a variable delay.
pub struct DelayLine {
    l: Box<[f32]>,
    r: Box<[f32]>,
    /// Where the next block is written.
    pos: usize,
}

impl Default for DelayLine {
    fn default() -> Self {
        Self::new()
    }
}

impl DelayLine {
    pub fn new() -> Self {
        DelayLine { l: vec![0.0; RING].into_boxed_slice(), r: vec![0.0; RING].into_boxed_slice(), pos: 0 }
    }

    /// Appends a block of at most [`BLOCK`] frames.
    pub fn write(&mut self, l: &[f32], r: &[f32]) {
        let n = l.len();
        let first = n.min(RING - self.pos);
        self.l[self.pos..self.pos + first].copy_from_slice(&l[..first]);
        self.r[self.pos..self.pos + first].copy_from_slice(&r[..first]);
        self.l[..n - first].copy_from_slice(&l[first..]);
        self.r[..n - first].copy_from_slice(&r[first..]);
        self.pos = (self.pos + n) % RING;
    }

    /// The last block written, `d` frames earlier (`d` at most [`PDC_MAX`]). With `d` 0 it
    /// is the block itself, bit for bit.
    pub fn read(&self, d: usize, l: &mut [f32], r: &mut [f32]) {
        let n = l.len();
        let start = (self.pos + 2 * RING - n - d.min(PDC_MAX)) % RING;
        let first = n.min(RING - start);
        l[..first].copy_from_slice(&self.l[start..start + first]);
        r[..first].copy_from_slice(&self.r[start..start + first]);
        l[first..].copy_from_slice(&self.l[..n - first]);
        r[first..].copy_from_slice(&self.r[..n - first]);
    }
}

/// The delays for one run.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Delay of each track's sends.
    pub send: [u32; MAX_TRACKS],
    /// Delay of each track's direct path to the master.
    pub direct: [u32; MAX_TRACKS],
    /// Delay of each return's output.
    pub ret: [u32; MAX_RETURNS],
    /// Extra delay applied to track feeds entering each return when earlier returns feed it.
    pub ret_in: [u32; MAX_RETURNS],
    /// Largest track latency (T) and largest return latency (R).
    pub tracks: u32,
    pub returns: u32,
    /// A delay was cut to [`PDC_MAX`].
    pub clamped: bool,
}

impl Plan {
    pub fn new(tracks: &[u32; MAX_TRACKS], returns: &[u32; MAX_RETURNS]) -> Plan {
        Self::new_with_chains(tracks, returns, &[[false; MAX_RETURNS]; MAX_RETURNS])
    }

    /// Computes compensation delays including forward-only return-to-return sends (`src < dst`).
    pub fn new_with_chains(
        tracks: &[u32; MAX_TRACKS],
        returns: &[u32; MAX_RETURNS],
        ret_edges: &[[bool; MAX_RETURNS]; MAX_RETURNS],
    ) -> Plan {
        let t = tracks.iter().copied().max().unwrap_or(0);
        let cap = PDC_MAX as u32;
        let mut entry = [0u32; MAX_RETURNS];
        for dst in 0..MAX_RETURNS {
            let mut max_in = 0u32;
            for src in 0..dst {
                if ret_edges[src][dst] {
                    max_in = max_in.max(entry[src] + returns[src]);
                }
            }
            entry[dst] = max_in;
        }
        let r = (0..MAX_RETURNS).map(|j| entry[j] + returns[j]).max().unwrap_or(0);
        let mut p = Plan { tracks: t, returns: r, ..Plan::default() };
        for (i, &lt) in tracks.iter().enumerate() {
            let send = t - lt;
            let direct = send + r;
            p.clamped |= direct > cap;
            p.send[i] = send.min(cap);
            p.direct[i] = direct.min(cap);
        }
        for (j, &lr) in returns.iter().enumerate() {
            let out = r - (entry[j] + lr);
            p.clamped |= out > cap || entry[j] > cap;
            p.ret_in[j] = entry[j].min(cap);
            p.ret[j] = out.min(cap);
        }
        p
    }
}
