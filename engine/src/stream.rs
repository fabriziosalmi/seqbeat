//! Disk streaming for long samples.
//!
//! A streamed sample keeps only a *head* in memory: the frames around the clip start
//! (a quarter bar before it, at least a bar and a quarter after it), stored in the
//! file's own format. Everything else is read from disk into *windows*: fixed ring
//! buffers, two per track (the clip that plays and the one that takes over at the
//! bar), allocated once when the engine is created.
//!
//! The audio thread reads frames by their absolute index in the file: from the head,
//! or from the window bound to the sample. It never waits; a frame that is not there
//! yet plays as silence and is counted in [`crate::Shared::stream_misses`]. It tells
//! the reader which sample it needs and where it is by two atomics per window.
//!
//! The reader (a thread outside the engine, which owns the decoders) asks
//! [`Streamer::next_request`] what to read and hands the frames to [`Streamer::write`].
//! While the play position is inside the head, the window is filled from the end of
//! the head, so a launch or a loop back to the clip start never waits for the disk.
//!
//! Window data is published with a sequence lock: the reader moves the valid range
//! (or bumps a generation on a reset) before it overwrites frames, and the audio
//! thread checks again after reading, so it never uses a frame that was replaced
//! under it. Samples are stored in atomics, so there is no data race either way.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicU32, AtomicU64, fence};
use std::sync::{Arc, Mutex, Weak};

/// Windows per track: the playing clip and the next one.
pub const WINDOWS_PER_TRACK: usize = 2;
/// Window length in source frames: 4 s at 48 kHz (4.35 s at 44.1 kHz, 2 s at 96 kHz).
pub const WINDOW_FRAMES: u64 = 192_000;
/// Frames kept behind the play position, for interpolation and small rewinds.
pub const KEEP_BEHIND: u64 = 4_096;
/// Most frames the reader is asked for at once (about 0.37 s at 44.1 kHz).
pub const CHUNK_FRAMES: u64 = 16_384;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Head audio, interleaved stereo, in the file's own resolution.
enum Head {
    /// 16-bit sources: stored exactly as integers.
    I16(Box<[i16]>),
    /// Everything else (24-bit fits a float exactly).
    F32(Box<[f32]>),
}

/// A long sample: its length, rate and head. Shared by the clips that play it.
pub struct StreamSource {
    pub id: u64,
    /// Frames in the file.
    pub frames: u64,
    /// Frames per second of the file.
    pub rate: f64,
    /// First frame held in the head.
    pub head_start: u64,
    head_len: u64,
    head: Head,
}

impl fmt::Debug for StreamSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StreamSource {{ id: {}, frames: {}, rate: {}, head: {}+{} }}", self.id, self.frames, self.rate, self.head_start, self.head_len)
    }
}

impl PartialEq for StreamSource {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}

impl StreamSource {
    /// Builds a source whose head holds `l`/`r` (`r` None for mono) starting at file
    /// frame `head_start`. With `as_i16` the head is stored as 16-bit integers: exact
    /// for 16-bit files, whose decoded floats are integers divided by 32768.
    pub fn new(frames: u64, rate: f64, head_start: u64, l: &[f32], r: Option<&[f32]>, as_i16: bool) -> Arc<StreamSource> {
        let r = r.filter(|r| r.len() == l.len()).unwrap_or(l);
        let clean = |x: f32| if x.is_finite() { x.clamp(-4.0, 4.0) } else { 0.0 };
        let pairs = l.iter().zip(r.iter());
        let head = if as_i16 {
            let q = |x: f32| (clean(x) * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
            Head::I16(pairs.flat_map(|(&a, &b)| [q(a), q(b)]).collect())
        } else {
            Head::F32(pairs.flat_map(|(&a, &b)| [clean(a), clean(b)]).collect())
        };
        Arc::new(StreamSource {
            id: NEXT_ID.fetch_add(1, Relaxed),
            frames,
            rate: if rate.is_finite() && rate > 0.0 { rate } else { 48_000.0 },
            head_start,
            head_len: l.len() as u64,
            head,
        })
    }

    /// One past the last frame of the head.
    pub fn head_end(&self) -> u64 {
        self.head_start + self.head_len
    }

    /// Bytes the head takes in memory.
    pub fn head_bytes(&self) -> usize {
        match &self.head {
            Head::I16(v) => v.len() * 2,
            Head::F32(v) => v.len() * 4,
        }
    }

    /// Copies frames `k..k + l.len()` from the head, if it holds all of them.
    #[inline]
    pub fn head_into(&self, k: u64, l: &mut [f32], r: &mut [f32]) -> bool {
        let n = l.len().min(r.len()) as u64;
        if k < self.head_start || k + n > self.head_end() {
            return false;
        }
        let i = ((k - self.head_start) * 2) as usize;
        match &self.head {
            Head::I16(v) => {
                for (j, f) in v[i..i + 2 * n as usize].as_chunks::<2>().0.iter().enumerate() {
                    l[j] = f[0] as f32 / 32768.0;
                    r[j] = f[1] as f32 / 32768.0;
                }
            }
            Head::F32(v) => {
                for (j, f) in v[i..i + 2 * n as usize].as_chunks::<2>().0.iter().enumerate() {
                    l[j] = f[0];
                    r[j] = f[1];
                }
            }
        }
        true
    }

    #[inline]
    pub fn head_frame(&self, k: u64) -> Option<(f32, f32)> {
        if k < self.head_start || k >= self.head_end() {
            return None;
        }
        let i = ((k - self.head_start) * 2) as usize;
        Some(match &self.head {
            Head::I16(v) => (v[i] as f32 / 32768.0, v[i + 1] as f32 / 32768.0),
            Head::F32(v) => (v[i], v[i + 1]),
        })
    }
}

/// A ring buffer of decoded frames of one source, indexed by file frame.
pub struct Window {
    cap: u64,
    l: Box<[AtomicU32]>,
    r: Box<[AtomicU32]>,
    // Written by the audio thread.
    want_source: AtomicU64,
    want_pos: AtomicU64,
    // Written by the reader.
    seq: AtomicU64,
    source: AtomicU64,
    lo: AtomicU64,
    hi: AtomicU64,
    // Reader only: how far ahead of the play position the window restarts when it has
    // fallen behind, whether it is still catching up, the last target it planned for,
    // and the play position at the last reset.
    chase: AtomicU64,
    catching: AtomicU64,
    last_target: AtomicU64,
    reset_pos: AtomicU64,
}

impl Window {
    fn new(cap: u64) -> Window {
        let buf = || (0..cap).map(|_| AtomicU32::new(0)).collect::<Box<[AtomicU32]>>();
        Window {
            cap,
            l: buf(),
            r: buf(),
            want_source: AtomicU64::new(0),
            want_pos: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            source: AtomicU64::new(0),
            lo: AtomicU64::new(0),
            hi: AtomicU64::new(0),
            chase: AtomicU64::new(0),
            catching: AtomicU64::new(0),
            last_target: AtomicU64::new(0),
            reset_pos: AtomicU64::new(0),
        }
    }

    /// Audio thread: asks for `source`, now playing around file frame `pos`.
    #[inline]
    pub fn request(&self, source: u64, pos: u64) {
        self.want_pos.store(pos, Relaxed);
        self.want_source.store(source, Release);
    }

    /// Audio thread: frame `k` of `source`, if the window holds it.
    #[inline]
    pub fn read(&self, source: u64, k: u64) -> Option<(f32, f32)> {
        let g = self.seq.load(Acquire);
        if g & 1 == 1 || self.source.load(Relaxed) != source || k >= self.hi.load(Acquire) || k < self.lo.load(Relaxed) {
            return None;
        }
        let i = (k % self.cap) as usize;
        let v = (f32::from_bits(self.l[i].load(Relaxed)), f32::from_bits(self.r[i].load(Relaxed)));
        fence(Acquire);
        if self.seq.load(Relaxed) != g || k < self.lo.load(Relaxed) {
            return None;
        }
        Some(v)
    }

    /// Audio thread: copies frames `k..k + l.len()` of `source`, if the window holds all
    /// of them and none was replaced while copying.
    #[inline]
    pub fn read_into(&self, source: u64, k: u64, l: &mut [f32], r: &mut [f32]) -> bool {
        let n = l.len().min(r.len()) as u64;
        let g = self.seq.load(Acquire);
        if g & 1 == 1 || self.source.load(Relaxed) != source || k + n > self.hi.load(Acquire) || k < self.lo.load(Relaxed) {
            return false;
        }
        for j in 0..n as usize {
            let i = ((k + j as u64) % self.cap) as usize;
            l[j] = f32::from_bits(self.l[i].load(Relaxed));
            r[j] = f32::from_bits(self.r[i].load(Relaxed));
        }
        fence(Acquire);
        self.seq.load(Relaxed) == g && k >= self.lo.load(Relaxed)
    }

    /// Reader: empties the window and points it at `start` of `source`.
    fn reset(&self, source: u64, start: u64) {
        let g = self.seq.load(Relaxed);
        self.seq.store(g + 1, Relaxed);
        fence(Release);
        self.source.store(source, Relaxed);
        self.lo.store(start, Relaxed);
        self.hi.store(start, Relaxed);
        self.seq.store(g + 2, Release);
    }

    /// Reader: appends frames at the end of the valid range. Returns false (and writes
    /// nothing) if the window moved on since the request.
    fn append(&self, source: u64, start: u64, l: &[f32], r: &[f32]) -> bool {
        let n = l.len().min(r.len()) as u64;
        if self.source.load(Relaxed) != source || start != self.hi.load(Relaxed) || n == 0 || n > self.cap {
            return false;
        }
        let end = start + n;
        let lo = end.saturating_sub(self.cap);
        if lo > self.lo.load(Relaxed) {
            // Frames below `lo` are about to be overwritten: invalidate them first.
            self.lo.store(lo, Relaxed);
            fence(Release);
        }
        for j in 0..n {
            let i = ((start + j) % self.cap) as usize;
            self.l[i].store(l[j as usize].to_bits(), Relaxed);
            self.r[i].store(r[j as usize].to_bits(), Relaxed);
        }
        self.hi.store(end, Release);
        true
    }
}

/// What the reader should decode next: `frames` frames of `source` from `start`, for window `window`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub window: u32,
    pub frames: u32,
    pub source: u64,
    pub start: u64,
}

/// The windows and the sources, as the reader sees them. One reader at a time.
pub struct Streamer {
    windows: Arc<[Window]>,
    sources: Mutex<HashMap<u64, Weak<StreamSource>>>,
    next: Mutex<usize>,
}

impl Streamer {
    pub fn new(count: usize, cap: u64) -> Arc<Streamer> {
        Arc::new(Streamer {
            windows: (0..count).map(|_| Window::new(cap)).collect(),
            sources: Mutex::new(HashMap::new()),
            next: Mutex::new(0),
        })
    }

    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    /// Bytes of window memory.
    pub fn window_bytes(&self) -> usize {
        self.windows.len() * self.windows.first().map_or(0, |w| w.cap as usize * 8)
    }

    /// Makes a source known to the reader. Clips keep it alive; the reader forgets it
    /// when the last clip goes.
    pub fn register(&self, s: &Arc<StreamSource>) {
        let mut m = self.sources.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, w| w.strong_count() > 0);
        m.insert(s.id, Arc::downgrade(s));
    }

    fn source(&self, id: u64) -> Option<Arc<StreamSource>> {
        self.sources.lock().unwrap_or_else(|e| e.into_inner()).get(&id).and_then(Weak::upgrade)
    }

    /// The next read the reader should do, or None when every window is full enough.
    /// Windows are served round robin, so one slow file does not starve the others.
    pub fn next_request(&self) -> Option<Request> {
        let n = self.windows.len();
        let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
        for step in 0..n {
            let i = (*next + step) % n;
            if let Some(r) = self.plan(i) {
                *next = (i + 1) % n;
                return Some(r);
            }
        }
        None
    }

    fn plan(&self, i: usize) -> Option<Request> {
        let w = &self.windows[i];
        let id = w.want_source.load(Acquire);
        if id == 0 {
            return None;
        }
        let src = self.source(id)?;
        let pos = w.want_pos.load(Relaxed);
        // Inside the head the window prepares what follows it.
        let in_head = pos >= src.head_start && pos < src.head_end();
        let target = if in_head { src.head_end() } else { pos };
        if target >= src.frames {
            return None;
        }
        let same = w.source.load(Relaxed) == id;
        let forward = same && target >= w.last_target.load(Relaxed);
        w.last_target.store(target, Relaxed);
        let (lo, hi) = (w.lo.load(Relaxed), w.hi.load(Relaxed));
        let reset = |start: u64| {
            w.reset_pos.store(pos, Relaxed);
            w.reset(id, start);
        };
        if !same {
            w.chase.store(0, Relaxed);
            w.catching.store(0, Relaxed);
            reset(target);
        } else if target > hi && !in_head {
            // Playback overtook the window: a read that starts at the play position
            // cannot land before playback passes it. Start ahead of it by what played
            // while the last read was in flight, plus a chunk; if that is still not
            // enough, by twice the last lead.
            let flight = pos.saturating_sub(w.reset_pos.load(Relaxed));
            let again = if w.catching.load(Relaxed) == 1 { w.chase.load(Relaxed) * 2 } else { 0 };
            let chase = (flight + CHUNK_FRAMES).max(again).clamp(CHUNK_FRAMES, w.cap / 2);
            w.chase.store(chase, Relaxed);
            w.catching.store(1, Relaxed);
            let start = target + chase;
            if start >= src.frames {
                return None;
            }
            reset(start);
        } else if target < lo && !(forward && w.catching.load(Relaxed) == 1) {
            // A jump back (a catching-up window waits for playback to reach it instead).
            w.catching.store(0, Relaxed);
            reset(target);
        } else if target > hi {
            reset(target);
        } else if target >= lo {
            w.catching.store(0, Relaxed);
        }
        let hi = w.hi.load(Relaxed);
        let end = (target.saturating_sub(KEEP_BEHIND).max(w.lo.load(Relaxed)) + w.cap).min(src.frames);
        // Top up a whole chunk at a time (the final one may be shorter): a window that
        // follows playback a callback at a time would cost one disk read per callback.
        // What is left ahead meanwhile is at least cap - KEEP_BEHIND - CHUNK_FRAMES.
        if hi >= end || (end - hi < CHUNK_FRAMES && end < src.frames) {
            return None;
        }
        Some(Request { window: i as u32, frames: (end - hi).min(CHUNK_FRAMES) as u32, source: id, start: hi })
    }

    /// Hands decoded frames to a window. Returns false if they are no longer wanted.
    pub fn write(&self, req: &Request, l: &[f32], r: &[f32]) -> bool {
        self.windows.get(req.window as usize).is_some_and(|w| w.append(req.source, req.start, l, r))
    }
}
