//! Synthetic fields for tests and demos: an island, spectral noise, a cone, and three fields with
//! a known procedural tell (a sine-bump grid, a straight trench, a constant-width beach ring,
//! single-octave ridged noise).
use super::fft::{fft2, C};
use super::field::{Field, Rng};

pub const KINDS: [&str; 7] = ["island", "noise", "cone", "bumps", "trench", "ring", "ridged"];

/// Noise with all its power in a narrow ring around `wavelength` cells. Zero mean, unit standard
/// deviation.
pub fn band_noise(nx: usize, nz: usize, seed: u64, wavelength: f64) -> Vec<f32> {
    let (w, h) = (nx.next_power_of_two(), nz.next_power_of_two());
    let mut rng = Rng::new(seed);
    let mut a: Vec<C> = (0..w * h).map(|_| C::new(rng.normal(), 0.0)).collect();
    fft2(&mut a, w, h, false);
    let f0 = 1.0 / wavelength;
    for j in 0..h {
        let fz = if j <= h / 2 { j as f64 } else { j as f64 - h as f64 } / h as f64;
        for i in 0..w {
            let fx = if i <= w / 2 { i as f64 } else { i as f64 - w as f64 } / w as f64;
            let g = (-((fx.hypot(fz) - f0) / (0.25 * f0)).powi(2)).exp();
            a[j * w + i].re *= g;
            a[j * w + i].im *= g;
        }
    }
    fft2(&mut a, w, h, true);
    let mut out: Vec<f32> = Vec::with_capacity(nx * nz);
    for j in 0..nz {
        for i in 0..nx {
            out.push(a[j * w + i].re as f32);
        }
    }
    let n = out.len() as f64;
    let mean = out.iter().map(|&v| v as f64).sum::<f64>() / n;
    let sd = (out.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n).sqrt().max(1e-12);
    out.iter_mut().for_each(|v| *v = ((*v as f64 - mean) / sd) as f32);
    out
}

/// Isotropic multi-scale noise by spectral synthesis: power falls as f^-beta. Zero mean, unit
/// standard deviation. `beta` near 3 looks like rolling land; higher is smoother.
pub fn noise(nx: usize, nz: usize, seed: u64, beta: f64) -> Vec<f32> {
    let (w, h) = (nx.next_power_of_two(), nz.next_power_of_two());
    let mut rng = Rng::new(seed);
    let mut a: Vec<C> = (0..w * h).map(|_| C::new(rng.normal(), 0.0)).collect();
    fft2(&mut a, w, h, false);
    for j in 0..h {
        let fz = if j <= h / 2 { j as f64 } else { j as f64 - h as f64 } / h as f64;
        for i in 0..w {
            let fx = if i <= w / 2 { i as f64 } else { i as f64 - w as f64 } / w as f64;
            let f = fx.hypot(fz);
            let g = if f == 0.0 { 0.0 } else { f.powf(-beta / 2.0) };
            a[j * w + i].re *= g;
            a[j * w + i].im *= g;
        }
    }
    fft2(&mut a, w, h, true);
    let mut out: Vec<f32> = Vec::with_capacity(nx * nz);
    for j in 0..nz {
        for i in 0..nx {
            out.push(a[j * w + i].re as f32);
        }
    }
    let n = out.len() as f64;
    let mean = out.iter().map(|&v| v as f64).sum::<f64>() / n;
    let sd = (out.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n).sqrt().max(1e-12);
    out.iter_mut().for_each(|v| *v = ((*v as f64 - mean) / sd) as f32);
    out
}

/// Builds a synthetic field of `kind` (see `KINDS`).
pub fn make(kind: &str, nx: usize, nz: usize, cell: f64, seed: u64) -> Result<Field, String> {
    let mut f = Field::new(nx, nz, cell);
    let (cx, cz) = ((nx - 1) as f64 / 2.0, (nz - 1) as f64 / 2.0);
    let rmax = cx.min(cz);
    match kind {
        "island" => {
            let shape = noise(nx, nz, seed ^ 0xA1, 4.0);
            let hills = noise(nx, nz, seed ^ 0xB2, 3.4);
            let fine = noise(nx, nz, seed ^ 0xC3, 2.6);
            for j in 0..nz {
                for i in 0..nx {
                    let k = j * nx + i;
                    let r = ((i as f64 - cx).hypot(j as f64 - cz) / (0.78 * rmax)) * (1.0 + 0.22 * shape[k] as f64);
                    let mut base = 55.0 * (1.0 - r * r);
                    if base < -25.0 {
                        // Level the ocean floor off near 30 m deep.
                        base = -25.0 - 5.0 * (1.0 - ((base + 25.0) / 20.0).exp());
                    }
                    let land = (base / 55.0).clamp(0.0, 1.0);
                    f.h[k] = (base + (3.0 + 18.0 * land) * hills[k] as f64 + 0.8 * fine[k] as f64) as f32;
                }
            }
            f.sea_level = Some(0.0);
        }
        "noise" => {
            let n = noise(nx, nz, seed, 3.6);
            for (k, v) in n.iter().enumerate() {
                f.h[k] = 40.0 + 20.0 * v;
            }
        }
        "cone" => {
            let n = noise(nx, nz, seed, 2.0);
            for j in 0..nz {
                for i in 0..nx {
                    let k = j * nx + i;
                    let r = (i as f64 - cx).hypot(j as f64 - cz) / (0.9 * rmax);
                    f.h[k] = (60.0 * (1.0 - r) - 4.0 + 0.3 * n[k] as f64) as f32;
                }
            }
            f.sea_level = Some(0.0);
        }
        "bumps" => {
            let lambda = 12.0;
            for j in 0..nz {
                for i in 0..nx {
                    let (x, z) = (i as f64 / lambda, j as f64 / lambda);
                    f.h[j * nx + i] = (20.0 + 6.0 * (std::f64::consts::TAU * x).sin() * (std::f64::consts::TAU * z).sin()) as f32;
                }
            }
        }
        "trench" => {
            let n = noise(nx, nz, seed, 3.6);
            // A straight trench from 15% to 85% across, 12 m deep, about three cells wide, cut into
            // gentler noise than `noise` (12 m standard deviation).
            let (ax, az) = (0.15 * nx as f64, 0.25 * nz as f64);
            let (bx, bz) = (0.85 * nx as f64, 0.70 * nz as f64);
            let (dx, dz) = (bx - ax, bz - az);
            let len2 = dx * dx + dz * dz;
            for j in 0..nz {
                for i in 0..nx {
                    let (px, pz) = (i as f64 - ax, j as f64 - az);
                    let t = ((px * dx + pz * dz) / len2).clamp(0.0, 1.0);
                    let d = (px - t * dx).hypot(pz - t * dz);
                    let k = j * nx + i;
                    f.h[k] = (40.0 + 12.0 * n[k] as f64 - 12.0 * (-(d / 3.0).powi(2)).exp()) as f32;
                }
            }
        }
        "ring" => {
            // A smooth cone island: the beach band (0 to 2 m) is the same width all around.
            // The coast sits at 70% of the half-width.
            for j in 0..nz {
                for i in 0..nx {
                    let r = (i as f64 - cx).hypot(j as f64 - cz) / (0.7 * rmax);
                    f.h[j * nx + i] = (30.0 * (1.0 - r)) as f32;
                }
            }
            f.sea_level = Some(0.0);
        }
        "ridged" => {
            // One octave of ridged noise, the sharp-crested mountains of many terrain generators:
            // every peak is the same size, 16 cells apart.
            let n = band_noise(nx, nz, seed, 16.0);
            for (k, v) in n.iter().enumerate() {
                f.h[k] = (200.0 * (1.0 - v.abs() as f64).powi(2)) as f32;
            }
        }
        _ => return Err(format!("unknown kind `{kind}`; kinds: {}", KINDS.join(", "))),
    }
    Ok(f)
}
