//! Radix-2 complex FFT (1D and 2D, in place). Sizes must be powers of two.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct C {
    pub re: f64,
    pub im: f64,
}

impl C {
    pub fn new(re: f64, im: f64) -> C {
        C { re, im }
    }
    pub fn norm2(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
}

/// In-place FFT of `a` (length a power of two). `inverse` applies the 1/n scale.
pub fn fft(a: &mut [C], inverse: bool) {
    let n = a.len();
    assert!(n.is_power_of_two(), "fft size {n} is not a power of two");
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = std::f64::consts::TAU / len as f64 * if inverse { 1.0 } else { -1.0 };
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f64, 0.0f64);
            for k in 0..len / 2 {
                let u = a[start + k];
                let v = a[start + k + len / 2];
                let t = C::new(v.re * cr - v.im * ci, v.re * ci + v.im * cr);
                a[start + k] = C::new(u.re + t.re, u.im + t.im);
                a[start + k + len / 2] = C::new(u.re - t.re, u.im - t.im);
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
        }
        len <<= 1;
    }
    if inverse {
        let s = 1.0 / n as f64;
        for x in a.iter_mut() {
            x.re *= s;
            x.im *= s;
        }
    }
}

/// In-place 2D FFT of a row-major `w` x `h` grid (both powers of two).
pub fn fft2(a: &mut [C], w: usize, h: usize, inverse: bool) {
    assert_eq!(a.len(), w * h);
    for row in a.chunks_exact_mut(w) {
        fft(row, inverse);
    }
    let mut col = vec![C::default(); h];
    for i in 0..w {
        for j in 0..h {
            col[j] = a[j * w + i];
        }
        fft(&mut col, inverse);
        for j in 0..h {
            a[j * w + i] = col[j];
        }
    }
}
