//! The heightfield type, its files (`.f32` plus `.hf.json`, 16-bit PNG) and small grid helpers.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A regular grid of heights (meters), row-major: `h[j * nx + i]` is column i, row j.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub nx: usize,
    pub nz: usize,
    pub cell: f64,
    pub origin_x: f64,
    pub origin_z: f64,
    pub sea_level: Option<f64>,
    pub h: Vec<f32>,
}

impl Field {
    pub fn new(nx: usize, nz: usize, cell: f64) -> Field {
        Field { nx, nz, cell, origin_x: 0.0, origin_z: 0.0, sea_level: None, h: vec![0.0; nx * nz] }
    }

    /// Same grid (size, cell, origin, sea level), new values.
    pub fn like(&self, h: Vec<f32>) -> Field {
        assert_eq!(h.len(), self.nx * self.nz);
        Field { h, ..self.clone_header() }
    }

    pub fn clone_header(&self) -> Field {
        Field { nx: self.nx, nz: self.nz, cell: self.cell, origin_x: self.origin_x, origin_z: self.origin_z, sea_level: self.sea_level, h: Vec::new() }
    }

    #[inline]
    pub fn at(&self, i: usize, j: usize) -> f32 {
        self.h[j * self.nx + i]
    }

    /// Height at fractional grid coordinates (clamped to the grid), bilinear.
    pub fn sample_grid(&self, gx: f64, gz: f64) -> f64 {
        bilinear(&self.h, self.nx, self.nz, gx, gz)
    }

    /// Height at world coordinates, bilinear, clamped at the edges.
    pub fn sample_world(&self, x: f64, z: f64) -> f64 {
        let (gx, gz) = self.to_grid(x, z);
        self.sample_grid(gx, gz)
    }

    pub fn to_grid(&self, x: f64, z: f64) -> (f64, f64) {
        ((x - self.origin_x) / self.cell, (z - self.origin_z) / self.cell)
    }

    pub fn to_world(&self, gx: f64, gz: f64) -> (f64, f64) {
        (self.origin_x + gx * self.cell, self.origin_z + gz * self.cell)
    }

    pub fn inside_world(&self, x: f64, z: f64) -> bool {
        let (gx, gz) = self.to_grid(x, z);
        gx >= 0.0 && gz >= 0.0 && gx <= (self.nx - 1) as f64 && gz <= (self.nz - 1) as f64
    }

    pub fn min_max(&self) -> (f32, f32) {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &v in &self.h {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        (lo, hi)
    }

    pub fn header_json(&self) -> Value {
        let mut v = json!({"nx": self.nx, "nz": self.nz, "cell": self.cell, "originX": self.origin_x, "originZ": self.origin_z});
        if let Some(s) = self.sea_level {
            v["seaLevel"] = json!(s);
        }
        v
    }

    pub fn parse_header(v: &Value) -> Result<Field, String> {
        let u = |k: &str| v.get(k).and_then(Value::as_u64).map(|x| x as usize).ok_or_else(|| format!("header: `{k}` missing or not a whole number"));
        let f = |k: &str, d: Option<f64>| v.get(k).and_then(Value::as_f64).or(d).ok_or_else(|| format!("header: `{k}` missing or not a number"));
        let nx = u("nx")?;
        let nz = u("nz")?;
        let cell = f("cell", None)?;
        if nx < 2 || nz < 2 || !(cell > 0.0) {
            return Err(format!("header: need nx, nz >= 2 and cell > 0 (got {nx} x {nz}, cell {cell})"));
        }
        Ok(Field { nx, nz, cell, origin_x: f("originX", Some(0.0))?, origin_z: f("originZ", Some(0.0))?, sea_level: v.get("seaLevel").and_then(Value::as_f64), h: Vec::new() })
    }

    /// Reads `NAME.hf.json` and its `NAME.f32` (either path may be given).
    pub fn load(path: &Path) -> Result<Field, String> {
        let (hdr, data) = pair_paths(path);
        let text = std::fs::read_to_string(&hdr).map_err(|e| format!("{}: {e}", hdr.display()))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", hdr.display()))?;
        let mut f = Field::parse_header(&v).map_err(|e| format!("{}: {e}", hdr.display()))?;
        f.h = read_f32(&data, f.nx * f.nz)?;
        Ok(f)
    }

    /// Writes `NAME.f32` and `NAME.hf.json` for `base` = `DIR/NAME` (any extension on base is dropped).
    pub fn save(&self, base: &Path) -> Result<(PathBuf, PathBuf), String> {
        let (hdr, data) = pair_paths(base);
        let mut bytes = Vec::with_capacity(self.h.len() * 4);
        for v in &self.h {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&data, bytes).map_err(|e| format!("{}: {e}", data.display()))?;
        std::fs::write(&hdr, serde_json::to_vec_pretty(&self.header_json()).unwrap()).map_err(|e| format!("{}: {e}", hdr.display()))?;
        Ok((hdr, data))
    }

    /// Reads a grayscale PNG (8 or 16 bit): black is `min`, white is `max` meters.
    pub fn load_png(path: &Path, min: f64, max: f64, cell: f64) -> Result<Field, String> {
        let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?.to_luma16();
        let (w, h) = (img.width() as usize, img.height() as usize);
        if w < 2 || h < 2 {
            return Err(format!("{}: image is {w} x {h}, need at least 2 x 2", path.display()));
        }
        let mut f = Field::new(w, h, cell);
        for (k, p) in img.pixels().enumerate() {
            f.h[k] = (min + (max - min) * p.0[0] as f64 / 65535.0) as f32;
        }
        Ok(f)
    }

    /// Writes a 16-bit grayscale PNG: `min` maps to 0 and `max` to 65535 (values outside clamp).
    pub fn save_png16(&self, path: &Path, min: f64, max: f64) -> Result<(), String> {
        let span = if max > min { max - min } else { 1.0 };
        let px: Vec<u16> = self.h.iter().map(|&v| (((v as f64 - min) / span).clamp(0.0, 1.0) * 65535.0).round() as u16).collect();
        let img = image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(self.nx as u32, self.nz as u32, px).ok_or("png buffer size")?;
        img.save(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Central-difference gradient (dh/dx, dh/dz) in meters per meter at a cell.
    pub fn gradient(&self, i: usize, j: usize) -> (f64, f64) {
        let (nx, nz) = (self.nx, self.nz);
        let (i0, i1) = (i.saturating_sub(1), (i + 1).min(nx - 1));
        let (j0, j1) = (j.saturating_sub(1), (j + 1).min(nz - 1));
        let gx = (self.at(i1, j) - self.at(i0, j)) as f64 / ((i1 - i0) as f64 * self.cell);
        let gz = (self.at(i, j1) - self.at(i, j0)) as f64 / ((j1 - j0) as f64 * self.cell);
        (gx, gz)
    }

    /// Slope angle in degrees at every cell.
    pub fn slope_deg(&self) -> Vec<f32> {
        let mut out = vec![0f32; self.h.len()];
        for j in 0..self.nz {
            for i in 0..self.nx {
                let (gx, gz) = self.gradient(i, j);
                out[j * self.nx + i] = (gx.hypot(gz)).atan().to_degrees() as f32;
            }
        }
        out
    }
}

/// `X.hf.json` and `X.f32` for any of `X`, `X.f32`, `X.hf.json`.
pub fn pair_paths(p: &Path) -> (PathBuf, PathBuf) {
    let s = p.to_string_lossy();
    let base = s.strip_suffix(".hf.json").or_else(|| s.strip_suffix(".f32")).or_else(|| s.strip_suffix(".json")).unwrap_or(&s).to_owned();
    (PathBuf::from(format!("{base}.hf.json")), PathBuf::from(format!("{base}.f32")))
}

pub fn read_f32(path: &Path, n: usize) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() != n * 4 {
        return Err(format!("{}: {} bytes, the header needs {} ({} floats)", path.display(), bytes.len(), n * 4, n));
    }
    Ok(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// Bilinear sample of a row-major grid at fractional coordinates, clamped to the grid.
pub fn bilinear(h: &[f32], nx: usize, nz: usize, gx: f64, gz: f64) -> f64 {
    let gx = gx.clamp(0.0, (nx - 1) as f64);
    let gz = gz.clamp(0.0, (nz - 1) as f64);
    let i = (gx.floor() as usize).min(nx - 2);
    let j = (gz.floor() as usize).min(nz - 2);
    let (u, v) = (gx - i as f64, gz - j as f64);
    let a = h[j * nx + i] as f64;
    let b = h[j * nx + i + 1] as f64;
    let c = h[(j + 1) * nx + i] as f64;
    let d = h[(j + 1) * nx + i + 1] as f64;
    a * (1.0 - u) * (1.0 - v) + b * u * (1.0 - v) + c * (1.0 - u) * v + d * u * v
}

/// Separable Gaussian blur (sigma in cells), edges clamped. Sigma 0 returns a copy.
pub fn blur(h: &[f32], nx: usize, nz: usize, sigma: f64) -> Vec<f32> {
    if sigma <= 0.0 {
        return h.to_vec();
    }
    let r = (sigma * 3.0).ceil() as i64;
    let mut k: Vec<f64> = (-r..=r).map(|d| (-(d * d) as f64 / (2.0 * sigma * sigma)).exp()).collect();
    let s: f64 = k.iter().sum();
    k.iter_mut().for_each(|w| *w /= s);
    let mut tmp = vec![0f32; h.len()];
    for j in 0..nz {
        for i in 0..nx {
            let mut acc = 0.0;
            for (t, w) in k.iter().enumerate() {
                let ii = (i as i64 + t as i64 - r).clamp(0, nx as i64 - 1) as usize;
                acc += w * h[j * nx + ii] as f64;
            }
            tmp[j * nx + i] = acc as f32;
        }
    }
    let mut out = vec![0f32; h.len()];
    for j in 0..nz {
        for i in 0..nx {
            let mut acc = 0.0;
            for (t, w) in k.iter().enumerate() {
                let jj = (j as i64 + t as i64 - r).clamp(0, nz as i64 - 1) as usize;
                acc += w * tmp[jj * nx + i] as f64;
            }
            out[j * nx + i] = acc as f32;
        }
    }
    out
}

/// 5-point Laplacian in meters per cell squared (positive in hollows, negative on crests); edges 0.
pub fn laplacian(h: &[f32], nx: usize, nz: usize) -> Vec<f32> {
    let mut out = vec![0f32; h.len()];
    for j in 1..nz - 1 {
        for i in 1..nx - 1 {
            let c = h[j * nx + i];
            out[j * nx + i] = h[j * nx + i - 1] + h[j * nx + i + 1] + h[(j - 1) * nx + i] + h[(j + 1) * nx + i] - 4.0 * c;
        }
    }
    out
}

/// The q-quantile (0..1) of the finite values, by sorting a copy.
pub fn quantile(vals: &[f32], q: f64) -> f32 {
    let mut v: Vec<f32> = vals.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f64 * q.clamp(0.0, 1.0)).round() as usize]
}

/// Small deterministic generator (splitmix64), so results never depend on a crate version.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Standard normal (Box-Muller).
    pub fn normal(&mut self) -> f64 {
        let u = self.f64().max(1e-300);
        let v = self.f64();
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}
