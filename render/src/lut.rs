//! Hald CLUTs (the PNGs in the server's luts/ folder): a square image whose side is L³ holding
//! an n×n×n colour cube (n = L²), red fastest. Sampled trilinearly as the server does.

pub struct Lut {
    pub n: usize,
    /// lut[b][g][r] flattened: index (b·n + g)·n + r.
    data: Vec<[f32; 3]>,
}

impl Lut {
    pub fn from_png(bytes: &[u8]) -> Result<Lut, String> {
        let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?.to_rgb8();
        let (w, h) = (img.width() as usize, img.height() as usize);
        if w != h {
            return Err(format!("HaldCLUT must be square, got {w}x{h}"));
        }
        let n = ((w as f64).powf(2.0 / 3.0)).round() as usize;
        if n * n * n != w * w {
            return Err(format!("HaldCLUT {w}x{h} is not a Hald level"));
        }
        let data = img.as_raw().chunks_exact(3).map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]).collect();
        Ok(Lut { n, data })
    }

    /// An identity cube (tests).
    pub fn identity(n: usize) -> Lut {
        let mut data = Vec::with_capacity(n * n * n);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let f = |v: usize| v as f32 / (n - 1) as f32;
                    data.push([f(r), f(g), f(b)]);
                }
            }
        }
        Lut { n, data }
    }

    #[inline]
    pub fn sample(&self, c: [f32; 3]) -> [f32; 3] {
        let n = self.n;
        let m = (n - 1) as f32;
        let p = c.map(|v| v.clamp(0.0, 1.0) * m);
        let i0 = p.map(|v| v.floor() as usize);
        let i1 = i0.map(|v| (v + 1).min(n - 1));
        let t = [p[0] - i0[0] as f32, p[1] - i0[1] as f32, p[2] - i0[2] as f32];
        let at = |r: usize, g: usize, b: usize| self.data[(b * n + g) * n + r];
        let lerp = |a: [f32; 3], b: [f32; 3], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
        let c00 = lerp(at(i0[0], i0[1], i0[2]), at(i1[0], i0[1], i0[2]), t[0]);
        let c01 = lerp(at(i0[0], i1[1], i0[2]), at(i1[0], i1[1], i0[2]), t[0]);
        let c10 = lerp(at(i0[0], i0[1], i1[2]), at(i1[0], i0[1], i1[2]), t[0]);
        let c11 = lerp(at(i0[0], i1[1], i1[2]), at(i1[0], i1[1], i1[2]), t[0]);
        lerp(lerp(c00, c01, t[1]), lerp(c10, c11, t[1]), t[2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_samples_back() {
        let l = Lut::identity(16);
        for c in [[0.1, 0.5, 0.9], [0.0, 1.0, 0.33]] {
            let o = l.sample(c);
            for i in 0..3 {
                assert!((o[i] - c[i]).abs() < 1e-5);
            }
        }
    }
}
