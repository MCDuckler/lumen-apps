//! CAM16-UCS (Li et al. 2017) and spektrafilm's output gamut compression in it.
//!
//! A port of colour-science's `XYZ_to_CAM16UCS` / `CAM16UCS_to_XYZ` (CIECAM02 helpers with
//! the CAM16 matrix, Average surround, no illuminant discounting) and of
//! `gamut_compression.compress_rgb_cam16ucs_chroma`. XYZ has Y = 1 at white, scaled to 100
//! inside as colour's "reference" domain does. Checked against reference vectors baked from the
//! Python code (`common.json` → `tests`).

const M16: [[f64; 3]; 3] = [
    [0.401288, 0.650173, -0.051461],
    [-0.250268, 1.204414, 0.045854],
    [-0.002079, 0.048952, 0.953127],
];
// Average surround
const F: f64 = 1.0;
const C_SUR: f64 = 0.69;
const N_C: f64 = 1.0;
// CAM16-UCS
const C1: f64 = 0.007;
const C2: f64 = 0.0228;

fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

pub(crate) fn inverse(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let i = 1.0 / det;
    [
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * i,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * i,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * i,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * i,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * i,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * i,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * i,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * i,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * i,
        ],
    ]
}

/// Sign-preserving power (colour's `spow`).
#[inline]
fn spow(x: f64, p: f64) -> f64 {
    x.signum() * x.abs().powf(p)
}

/// The viewing conditions, precomputed for one white.
#[derive(Clone, Debug)]
pub struct Cam16 {
    m16_inv: [[f64; 3]; 3],
    d_rgb: [f64; 3],
    f_l: f64,
    f_l_4: f64,
    n_bb: f64,
    n_cb: f64,
    z: f64,
    a_w: f64,
    /// 1.64 − 0.29ⁿ raised to 0.73
    n_term: f64,
}

impl Cam16 {
    pub fn new(xyz_w: [f64; 3], l_a: f64, y_b: f64) -> Cam16 {
        let xyz_w = xyz_w.map(|v| v * 100.0);
        let y_w = xyz_w[1];
        let rgb_w = mul(&M16, xyz_w);
        let d = (F * (1.0 - (1.0 / 3.6) * ((-l_a - 42.0) / 92.0).exp())).clamp(0.0, 1.0);
        let n = y_b / y_w;
        let k = 1.0 / (5.0 * l_a + 1.0);
        let k4 = k.powi(4);
        let f_l = 0.2 * k4 * (5.0 * l_a) + 0.1 * (1.0 - k4).powi(2) * (5.0 * l_a).cbrt();
        let n_bb = 0.725 * (1.0 / n).powf(0.2);
        let z = 1.48 + n.sqrt();
        let d_rgb = [0, 1, 2].map(|i| d * y_w / rgb_w[i] + 1.0 - d);
        let mut c = Cam16 {
            m16_inv: inverse(&M16),
            d_rgb,
            f_l,
            f_l_4: f_l.powf(0.25),
            n_bb,
            n_cb: n_bb,
            z,
            a_w: 0.0,
            n_term: (1.64 - 0.29f64.powf(n)).powf(0.73),
        };
        let rgb_wc = [0, 1, 2].map(|i| d_rgb[i] * rgb_w[i]);
        let a = c.compress(rgb_wc);
        c.a_w = (2.0 * a[0] + a[1] + a[2] / 20.0 - 0.305) * n_bb;
        c
    }

    #[inline]
    fn compress(&self, rgb: [f64; 3]) -> [f64; 3] {
        rgb.map(|v| {
            let f = (self.f_l * v.abs() / 100.0).powf(0.42);
            400.0 * v.signum() * f / (27.13 + f) + 0.1
        })
    }

    #[inline]
    fn decompress(&self, rgb: [f64; 3]) -> [f64; 3] {
        rgb.map(|v| {
            let a = (v - 0.1).abs();
            (v - 0.1).signum() * 100.0 / self.f_l * spow(27.13 * a / (400.0 - a), 1.0 / 0.42)
        })
    }

    /// XYZ → (J', a', b').
    pub fn to_ucs(&self, xyz: [f64; 3]) -> [f64; 3] {
        let rgb = mul(&M16, xyz.map(|v| v * 100.0));
        let rgb_a = self.compress([0, 1, 2].map(|i| self.d_rgb[i] * rgb[i]));
        let a = rgb_a[0] - 12.0 * rgb_a[1] / 11.0 + rgb_a[2] / 11.0;
        let b = (rgb_a[0] + rgb_a[1] - 2.0 * rgb_a[2]) / 9.0;
        let h = b.atan2(a).to_degrees().rem_euclid(360.0);
        let e_t = 0.25 * ((2.0 + h * std::f64::consts::PI / 180.0).cos() + 3.8);
        let big_a = (2.0 * rgb_a[0] + rgb_a[1] + rgb_a[2] / 20.0 - 0.305) * self.n_bb;
        let ratio = if self.a_w == 0.0 { 0.0 } else { big_a / self.a_w };
        let j = 100.0 * spow(ratio, C_SUR * self.z);
        let den = rgb_a[0] + rgb_a[1] + 21.0 * rgb_a[2] / 20.0;
        let t = if den == 0.0 { 0.0 } else { (50000.0 / 13.0) * N_C * self.n_cb * e_t * (a * a + b * b).sqrt() / den };
        let c = spow(t, 0.9) * spow(j / 100.0, 0.5) * self.n_term;
        let m = c * self.f_l_4;
        let jp = (1.0 + 100.0 * C1) * j / (1.0 + C1 * j);
        let mp = (1.0 + C2 * m).ln() / C2;
        let hr = h.to_radians();
        [jp, mp * hr.cos(), mp * hr.sin()]
    }

    /// (J', a', b') → XYZ.
    pub fn from_ucs(&self, jab: [f64; 3]) -> [f64; 3] {
        let [jp, ap, bp] = jab;
        let j = -jp / (C1 * jp - 100.0 * C1 - 1.0);
        let mp = ap.hypot(bp);
        let m = ((C2 * mp).exp() - 1.0) / C2;
        let h = bp.atan2(ap).to_degrees().rem_euclid(360.0);
        let c = m / self.f_l_4;
        let j_prime = j.max(f64::EPSILON);
        let t = spow(c / ((j_prime / 100.0).sqrt() * self.n_term), 1.0 / 0.9);
        let e_t = 0.25 * ((2.0 + h * std::f64::consts::PI / 180.0).cos() + 3.8);
        let big_a = self.a_w * spow(j / 100.0, 1.0 / (C_SUR * self.z));
        let p1 = if t == 0.0 { 0.0 } else { (50000.0 / 13.0) * N_C * self.n_cb * e_t / t };
        let p2 = big_a / self.n_bb + 0.305;
        let p3 = 21.0 / 20.0;
        let hr = h.to_radians();
        let (s, co) = hr.sin_cos();
        let sdiv = |x: f64, y: f64| if y == 0.0 { 0.0 } else { x / y };
        let n = p2 * (2.0 + p3) * (460.0 / 1403.0);
        let (mut a, mut b);
        if s.abs() >= co.abs() {
            let p4 = sdiv(p1, s);
            b = n / (p4 + (2.0 + p3) * (220.0 / 1403.0) * sdiv(co, s) - (27.0 / 1403.0) + p3 * (6300.0 / 1403.0));
            a = b * sdiv(co, s);
        } else {
            let p5 = sdiv(p1, co);
            a = n / (p5 + (2.0 + p3) * (220.0 / 1403.0) - ((27.0 / 1403.0) - p3 * (6300.0 / 1403.0)) * sdiv(s, co));
            b = a * sdiv(s, co);
        }
        if t == 0.0 {
            a = 0.0;
            b = 0.0;
        }
        let rgb_a = [
            (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0,
            (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0,
            (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0,
        ];
        let rgb_c = self.decompress(rgb_a);
        let rgb = [0, 1, 2].map(|i| rgb_c[i] / self.d_rgb[i]);
        mul(&self.m16_inv, rgb).map(|v| v / 100.0)
    }
}

/// Reinhard knee (ACES RGC v1.3 form): identity up to `threshold`, asymptotic to `limit`.
#[inline]
fn knee(d: f64, threshold: f64, limit: f64, power: f64) -> f64 {
    if d <= threshold {
        return d;
    }
    let scale = limit - threshold;
    let x = (d - threshold) / scale;
    threshold + scale * x / (1.0 + x.powf(power)).powf(1.0 / power)
}

/// spektrafilm's default output gamut compression: CAM16-UCS lightness roll-off and chroma
/// reduction against the output RGB cube, hue kept.
#[derive(Clone, Debug)]
pub struct GamutCompress {
    pub cam: Cam16,
    pub to_xyz: [[f64; 3]; 3],
    pub from_xyz: [[f64; 3]; 3],
    pub knee: [f64; 3],
    pub lightness: [f64; 3],
    pub white_jp: f64,
    /// C_max(J', h') table: rows J' (l0..l1, nl), columns h' (h0 + i·dh, nh, wrapping).
    pub l0: f64,
    pub l1: f64,
    pub nl: usize,
    pub h0: f64,
    pub dh: f64,
    pub nh: usize,
    pub table: Vec<f64>,
}

impl GamutCompress {
    fn c_max(&self, l: f64, h: f64) -> f64 {
        let l = l.clamp(self.l0, self.l1);
        let hi = (h - self.h0) / self.dh;
        let hf = hi.floor();
        let h_lo = (hf as i64).rem_euclid(self.nh as i64) as usize;
        let h_hi = (h_lo + 1) % self.nh;
        let h_frac = hi - hf;
        let li = (l - self.l0) / (self.l1 - self.l0) * (self.nl - 1) as f64;
        let l_lo = (li.floor() as i64).clamp(0, self.nl as i64 - 2) as usize;
        let l_frac = li - l_lo as f64;
        let t = |a: usize, b: usize| self.table[a * self.nh + b];
        t(l_lo, h_lo) * (1.0 - l_frac) * (1.0 - h_frac)
            + t(l_lo, h_hi) * (1.0 - l_frac) * h_frac
            + t(l_lo + 1, h_lo) * l_frac * (1.0 - h_frac)
            + t(l_lo + 1, h_hi) * l_frac * h_frac
    }

    /// Linear output RGB → linear output RGB inside the cube.
    pub fn apply(&self, rgb: [f64; 3]) -> [f64; 3] {
        let jab = self.cam.to_ucs(mul(&self.to_xyz, rgb));
        let [lt, ll, lp] = self.lightness;
        let jp = knee(jab[0] / self.white_jp, lt, ll, lp) * self.white_jp;
        let cp = jab[1].hypot(jab[2]);
        let hp = jab[2].atan2(jab[1]);
        let cmax = self.c_max(jp, hp).max(1e-9);
        let cp_new = knee(cp / cmax, self.knee[0], self.knee[1], self.knee[2]) * cmax;
        let xyz = self.cam.from_ucs([jp, cp_new * hp.cos(), cp_new * hp.sin()]);
        mul(&self.from_xyz, xyz)
    }
}

pub(crate) fn mat_mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    mul(m, v)
}
