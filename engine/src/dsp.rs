//! Small DSP building blocks shared by the devices.

pub const TAU: f32 = std::f32::consts::TAU;
pub const PI: f32 = std::f32::consts::PI;

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline]
pub fn lin_to_db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

/// Per-sample coefficient of a one-pole smoother with time constant `tau_s`.
pub fn tau_coef(tau_s: f32, sr: f32) -> f32 {
    if tau_s <= 0.0 {
        0.0
    } else {
        (-1.0 / (tau_s * sr)).exp()
    }
}

/// Per-sample multiplier that makes an envelope fall by 60 dB in `t60_s`.
pub fn t60_coef(t60_s: f32, sr: f32) -> f32 {
    (-6.907_755 / (t60_s.max(1e-4) * sr)).exp()
}

/// xorshift32 noise source, uniform in [-1, 1).
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Rng(seed.max(1))
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        ((x >> 8) as f32 / 8_388_608.0) - 1.0
    }
}

/// One-pole parameter smoother.
#[derive(Clone, Copy)]
pub struct Smooth {
    pub cur: f32,
    pub target: f32,
    pub k: f32,
}

impl Smooth {
    pub fn new(v: f32, tau_s: f32, sr: f32) -> Self {
        Smooth { cur: v, target: v, k: tau_coef(tau_s, sr) }
    }

    #[inline]
    pub fn snap(&mut self) {
        self.cur = self.target;
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        (self.cur - self.target).abs() <= 1e-6
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        self.cur = self.target + (self.cur - self.target) * self.k;
        self.cur
    }
}

/// Transposed direct form II biquad with RBJ cookbook designs.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

struct Pre {
    cos: f32,
    alpha: f32,
}

fn pre(f: f32, q: f32, sr: f32) -> Pre {
    let f = f.clamp(10.0, sr * 0.49);
    let w0 = TAU * f / sr;
    Pre { cos: w0.cos(), alpha: w0.sin() / (2.0 * q.max(0.05)) }
}

impl Biquad {
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    fn set(&mut self, b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) {
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    pub fn lowpass(&mut self, f: f32, q: f32, sr: f32) {
        let p = pre(f, q, sr);
        let b = (1.0 - p.cos) / 2.0;
        self.set(b, 1.0 - p.cos, b, 1.0 + p.alpha, -2.0 * p.cos, 1.0 - p.alpha);
    }

    pub fn highpass(&mut self, f: f32, q: f32, sr: f32) {
        let p = pre(f, q, sr);
        let b = (1.0 + p.cos) / 2.0;
        self.set(b, -(1.0 + p.cos), b, 1.0 + p.alpha, -2.0 * p.cos, 1.0 - p.alpha);
    }

    /// Band-pass with 0 dB peak gain.
    pub fn bandpass(&mut self, f: f32, q: f32, sr: f32) {
        let p = pre(f, q, sr);
        self.set(p.alpha, 0.0, -p.alpha, 1.0 + p.alpha, -2.0 * p.cos, 1.0 - p.alpha);
    }

    /// Notch: a zero at `f`, `q` sets its width.
    pub fn notch(&mut self, f: f32, q: f32, sr: f32) {
        let p = pre(f, q, sr);
        self.set(1.0, -2.0 * p.cos, 1.0, 1.0 + p.alpha, -2.0 * p.cos, 1.0 - p.alpha);
    }

    pub fn peaking(&mut self, f: f32, q: f32, db: f32, sr: f32) {
        let p = pre(f, q, sr);
        let a = 10f32.powf(db / 40.0);
        self.set(
            1.0 + p.alpha * a,
            -2.0 * p.cos,
            1.0 - p.alpha * a,
            1.0 + p.alpha / a,
            -2.0 * p.cos,
            1.0 - p.alpha / a,
        );
    }

    /// Low shelf with slope S = 1.
    pub fn lowshelf(&mut self, f: f32, db: f32, sr: f32) {
        self.lowshelf_q(f, std::f32::consts::FRAC_1_SQRT_2, db, sr);
    }

    /// Low shelf whose Q shapes the knee (0.7071 is slope S = 1; higher makes a bump).
    pub fn lowshelf_q(&mut self, f: f32, q: f32, db: f32, sr: f32) {
        let p = pre(f, q, sr);
        let a = 10f32.powf(db / 40.0);
        let s = 2.0 * a.sqrt() * p.alpha;
        let c = p.cos;
        self.set(
            a * ((a + 1.0) - (a - 1.0) * c + s),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - s),
            (a + 1.0) + (a - 1.0) * c + s,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - s,
        );
    }

    /// High shelf with slope S = 1.
    pub fn highshelf(&mut self, f: f32, db: f32, sr: f32) {
        self.highshelf_q(f, std::f32::consts::FRAC_1_SQRT_2, db, sr);
    }

    /// High shelf whose Q shapes the knee, as [`Biquad::lowshelf_q`].
    pub fn highshelf_q(&mut self, f: f32, q: f32, db: f32, sr: f32) {
        let p = pre(f, q, sr);
        let a = 10f32.powf(db / 40.0);
        let s = 2.0 * a.sqrt() * p.alpha;
        let c = p.cos;
        self.set(
            a * ((a + 1.0) + (a - 1.0) * c + s),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - s),
            (a + 1.0) - (a - 1.0) * c + s,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - s,
        );
    }
}

/// Topology-preserving state variable filter (Simper). Stable under fast modulation.
#[derive(Clone, Copy, Default)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
}

pub struct SvfOut {
    pub low: f32,
    pub band: f32,
    pub high: f32,
}

impl Svf {
    /// `res` in 0..1 maps to Q from 0.5 to about 25.
    pub fn set(&mut self, f: f32, res: f32, sr: f32) {
        let f = f.clamp(10.0, sr * 0.45);
        let g = (PI * f / sr).tan();
        self.k = 2.0 - 1.96 * res.clamp(0.0, 1.0);
        self.a1 = 1.0 / (1.0 + g * (g + self.k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }

    #[inline]
    pub fn tick(&mut self, v0: f32) -> SvfOut {
        let v3 = v0 - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        SvfOut { low: v2, band: v1, high: v0 - self.k * v1 - v2 }
    }
}

/// One-pole low-pass, used for tone controls and feedback damping.
#[derive(Clone, Copy, Default)]
pub struct OnePole {
    a: f32,
    y: f32,
}

impl OnePole {
    pub fn set(&mut self, f: f32, sr: f32) {
        self.a = 1.0 - (-TAU * f.clamp(1.0, sr * 0.49) / sr).exp();
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        self.y += self.a * (x - self.y);
        self.y
    }
}

/// Coefficients of the two half-band filters of [`Os4`], from the polyphase IIR design of
/// Valenzuela and Constantinides as laid out by Laurent de Soras (HIIR). The first stage
/// (base rate to 2x) passes up to 0.46 of the base rate and stops 99 dB from 0.54; the
/// second (2x to 4x) stops 117 dB. Each runs as two chains of first-order all-passes.
pub const HALFBAND_1: [f32; 8] =
    [0.040_633_46, 0.150_505_13, 0.300_757_05, 0.460_774_5, 0.609_524_3, 0.738_503_8, 0.849_223_8, 0.949_742_8];
pub const HALFBAND_2: [f32; 4] = [0.042_454_71, 0.170_739_85, 0.393_319_9, 0.745_713_6];

/// A polyphase IIR half-band filter, used either to double the rate ([`Halfband::up`])
/// or to halve it ([`Halfband::down`]); one instance does one of the two. Causal and
/// minimum-delay: no latency, a group delay of a few samples.
#[derive(Clone, Copy)]
pub struct Halfband<const N: usize> {
    coef: [f32; N],
    x1: [f32; N],
    y1: [f32; N],
    odd: f32,
}

impl<const N: usize> Halfband<N> {
    pub const fn new(coef: [f32; N]) -> Self {
        Halfband { coef, x1: [0.0; N], y1: [0.0; N], odd: 0.0 }
    }

    /// The all-pass chain of coefficients `first`, `first + 2`, ... at the low rate.
    #[inline]
    fn chain(&mut self, first: usize, x: f32) -> f32 {
        let mut v = x;
        let mut i = first;
        while i < N {
            let y = self.coef[i] * (v - self.y1[i]) + self.x1[i];
            self.x1[i] = v;
            self.y1[i] = y;
            v = y;
            i += 2;
        }
        v
    }

    /// One input sample at the low rate, two output samples at twice the rate.
    #[inline]
    pub fn up(&mut self, x: f32) -> [f32; 2] {
        [self.chain(0, x), self.chain(1, x)]
    }

    /// Two input samples at the high rate, one output sample at half the rate.
    #[inline]
    pub fn down(&mut self, x: [f32; 2]) -> f32 {
        let a = self.chain(0, x[0]);
        let b = self.chain(1, self.odd);
        self.odd = x[1];
        0.5 * (a + b)
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.coef);
    }
}

/// 4x oversampling of one channel: [`Os4::up`] gives four samples at four times the
/// rate, [`Os4::down`] takes four back. What a device does in between runs at 4x, so the
/// harmonics a nonlinearity makes up to 1.5 times the base rate are filtered out instead
/// of folding back. No latency; the round trip delays low frequencies by about 4.9
/// samples of the base rate (measured in the engine tests).
#[derive(Clone, Copy)]
pub struct Os4 {
    up1: Halfband<8>,
    up2: Halfband<4>,
    down2: Halfband<4>,
    down1: Halfband<8>,
}

impl Default for Os4 {
    fn default() -> Self {
        Os4 {
            up1: Halfband::new(HALFBAND_1),
            up2: Halfband::new(HALFBAND_2),
            down2: Halfband::new(HALFBAND_2),
            down1: Halfband::new(HALFBAND_1),
        }
    }
}

impl Os4 {
    #[inline]
    pub fn up(&mut self, x: f32) -> [f32; 4] {
        let [a, b] = self.up1.up(x);
        let [u0, u1] = self.up2.up(a);
        let [u2, u3] = self.up2.up(b);
        [u0, u1, u2, u3]
    }

    #[inline]
    pub fn down(&mut self, u: [f32; 4]) -> f32 {
        let a = self.down2.down([u[0], u[1]]);
        let b = self.down2.down([u[2], u[3]]);
        self.down1.down([a, b])
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// A 4th-order Linkwitz-Riley low-pass or high-pass: two Butterworth sections.
#[derive(Clone, Copy, Default)]
pub struct Lr4([Biquad; 2]);

impl Lr4 {
    pub fn set(&mut self, high: bool, f: f32, sr: f32) {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        for b in &mut self.0 {
            if high { b.highpass(f, q, sr) } else { b.lowpass(f, q, sr) }
        }
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = self.0[0].tick(x);
        self.0[1].tick(y)
    }
}

/// Runs `f(channel, x)` on every sample of both channels at 4x: up, `f` four times, down.
#[inline]
pub fn oversampled(os: &mut [Os4; 2], left: &mut [f32], right: &mut [f32], mut f: impl FnMut(usize, f32) -> f32) {
    for (ch, (buf, os)) in [left, right].into_iter().zip(os.iter_mut()).enumerate() {
        for x in buf.iter_mut() {
            let mut u = os.up(*x);
            for v in &mut u {
                *v = f(ch, *v);
            }
            *x = os.down(u);
        }
    }
}
