//! Finds the tells of procedural terrain:
//! (a) periodic features: windowed autocorrelation of curvature, unbiased for the window taper,
//!     reports the strongest repeat outside the central lobe (regular bumps, combed ripples);
//! (b) long straight ridges and gullies, at two scales of band-passed height: thin curvature
//!     extremes propose lines through a Hough transform; each line is then walked and counts
//!     where it is a valley floor (or crest) across its own direction; the longest run with
//!     short gaps is its length;
//! (c) an even coast: beach band (sea level to sea level + beach height) and shallows band (sea
//!     level down to a depth) widths measured along the slope at every coast crossing, grouped in
//!     square segments of a set length; the coefficient of variation per segment;
//! (d) relief on one scale: the height spectrum (Welch average of detrended, tapered tiles) summed
//!     in half-octave bands. A band whose energy stands well above the bands one octave either side
//!     is relief made at one size (single-octave or ridged noise); a spectrum that falls too slowly
//!     toward fine scales is noise that erosion never smoothed. Thresholds were set on 18 real
//!     elevation tiles (mountains, canyons, loess, plains, dunes) and on synthetic ridged noise.
use super::draw::{box_px, decorate, px, shade, Canvas, ShadeOpts};
use super::fft::{fft2, C};
use super::field::{bilinear, blur, laplacian, quantile, Field};
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct Opts {
    /// Window side in cells (power of two).
    pub window: usize,
    /// A repeat this strong (0 to 1) or stronger fails.
    pub periodic_max: f64,
    /// Shortest repeat distance considered, in cells.
    pub min_lag: usize,
    /// Straight runs at least this long (meters) fail. None: 60 cells.
    pub line_min_m: Option<f64>,
    /// Curvature magnitude quantile for line candidates.
    pub line_quantile: f64,
    /// Blur (cells) before curvature for lines.
    pub line_smooth: f64,
    /// Largest gap inside a straight run, in cells.
    pub line_gap: f64,
    /// Sea level override (else the header's).
    pub sea: Option<f64>,
    pub beach_h: f64,
    pub shallow_d: f64,
    /// Coast segment side in meters.
    pub segment_m: f64,
    /// A segment with a width CV below this is too even.
    pub coast_cv_min: f64,
    /// The coast fails when this share of segments (or more) is too even, in either band.
    pub coast_even_share: f64,
    /// Longest band width measured, in meters.
    pub coast_max_m: f64,
    /// A half-octave band with this many times the energy of the bands one octave either side
    /// (geometric mean) fails.
    pub scale_peak_max: f64,
    /// A spectral slope (power falls as wavenumber^-slope) under this fails.
    pub scale_slope_min: f64,
}

impl Default for Opts {
    fn default() -> Opts {
        Opts {
            window: 64,
            periodic_max: 0.5,
            min_lag: 3,
            line_min_m: None,
            line_quantile: 0.7,
            line_smooth: 1.5,
            line_gap: 2.0,
            sea: None,
            beach_h: 2.0,
            shallow_d: 3.0,
            segment_m: 200.0,
            coast_cv_min: 0.15,
            coast_even_share: 0.5,
            coast_max_m: 300.0,
            scale_peak_max: 2.0,
            scale_slope_min: 2.5,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PeriodicHit {
    /// Window in grid cells: x0, z0, side.
    pub x0: usize,
    pub z0: usize,
    pub side: usize,
    pub strength: f64,
    pub lag: (i64, i64),
    pub wavelength_m: f64,
    pub direction_deg: f64,
}

#[derive(Clone, Debug)]
pub struct LineHit {
    pub kind: &'static str,
    /// Ends in grid coordinates.
    pub a: (f64, f64),
    pub b: (f64, f64),
    pub length_m: f64,
    pub angle_deg: f64,
    pub cover: f64,
}

#[derive(Clone, Debug)]
pub struct Segment {
    /// Tile in grid cells: x0, z0, side.
    pub x0: f64,
    pub z0: f64,
    pub side: f64,
    pub samples: usize,
    pub beach_mean_m: f64,
    pub beach_cv: Option<f64>,
    pub shallow_mean_m: f64,
    pub shallow_cv: Option<f64>,
    pub even_beach: bool,
    pub even_shallow: bool,
}

#[derive(Clone, Debug)]
pub struct CoastSample {
    pub x: f64,
    pub z: f64,
    pub beach_m: f64,
    pub shallow_m: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub windows_checked: usize,
    pub periodic: Vec<PeriodicHit>,
    pub periodic_max: f64,
    pub periodic_pass: bool,
    pub line_min_m: f64,
    pub lines: Vec<LineHit>,
    pub longest_line_m: f64,
    pub lines_pass: bool,
    pub coast: Option<CoastReport>,
    pub scale: ScaleReport,
}

#[derive(Clone, Debug, Default)]
pub struct ScaleBand {
    /// Center wavelength of the half-octave band.
    pub wavelength_m: f64,
    /// Share of the measured relief energy in this band.
    pub share: f64,
}

#[derive(Clone, Debug, Default)]
pub struct ScaleReport {
    /// Why the check did not run (a small or near-flat field); it then passes.
    pub skipped: Option<String>,
    pub tile: usize,
    pub tiles: usize,
    /// RMS height after removing each tile's plane.
    pub relief_rms_m: f64,
    pub bands: Vec<ScaleBand>,
    pub peak_ratio: f64,
    pub peak_wavelength_m: f64,
    pub peak_pass: bool,
    pub slope: f64,
    pub slope_pass: bool,
}

impl ScaleReport {
    pub fn pass(&self) -> bool {
        self.skipped.is_some() || (self.peak_pass && self.slope_pass)
    }
}

#[derive(Clone, Debug, Default)]
pub struct CoastReport {
    pub sea_level: f64,
    pub samples: Vec<CoastSample>,
    pub segments: Vec<Segment>,
    pub median_beach_cv: Option<f64>,
    pub median_shallow_cv: Option<f64>,
    pub share_even_beach: f64,
    pub share_even_shallow: f64,
    pub pass: bool,
}

impl Report {
    pub fn pass(&self) -> bool {
        self.periodic_pass && self.lines_pass && self.coast.as_ref().is_none_or(|c| c.pass) && self.scale.pass()
    }
}

pub fn analyze(f: &Field, o: &Opts) -> Result<Report, String> {
    if !o.window.is_power_of_two() || o.window < 8 {
        return Err(format!("window {} must be a power of two, at least 8", o.window));
    }
    let sea = o.sea.or(f.sea_level);
    let mut r = Report::default();
    periodic(f, sea, o, &mut r);
    lines(f, sea, o, &mut r);
    if let Some(s) = sea {
        r.coast = Some(coast(f, s, o));
    }
    r.scale = scale(f, o);
    Ok(r)
}

// ---------- (a) periodic ----------

fn periodic(f: &Field, sea: Option<f64>, o: &Opts, r: &mut Report) {
    let (nx, nz) = (f.nx, f.nz);
    let w = o.window.min(nx.min(nz).next_power_of_two() / 2).max(8);
    if nx < w || nz < w {
        r.periodic_pass = true;
        return;
    }
    let lap = laplacian(&f.h, nx, nz);
    let p = 2 * w;
    let hann: Vec<f64> = (0..w).map(|t| 0.5 - 0.5 * (std::f64::consts::TAU * (t as f64 + 0.5) / w as f64).cos()).collect();
    // Autocorrelation of the taper itself, to undo its bias.
    let mut wa = vec![C::default(); p * p];
    for j in 0..w {
        for i in 0..w {
            wa[j * p + i].re = hann[i] * hann[j] * hann[i] * hann[j];
        }
    }
    let wr = autocorr(&mut wa, p);
    let step = w / 2;
    let mut xs: Vec<usize> = (0..=nx - w).step_by(step).collect();
    let mut zs: Vec<usize> = (0..=nz - w).step_by(step).collect();
    if *xs.last().unwrap() != nx - w {
        xs.push(nx - w);
    }
    if *zs.last().unwrap() != nz - w {
        zs.push(nz - w);
    }
    // First pass: curvature RMS per window, to skip near-flat windows.
    let mut wins: Vec<(usize, usize, f64)> = Vec::new();
    for &z0 in &zs {
        for &x0 in &xs {
            let mut land = 0usize;
            let mut s2 = 0.0;
            for j in z0..z0 + w {
                for i in x0..x0 + w {
                    let k = j * nx + i;
                    if sea.is_none_or(|s| f.h[k] as f64 > s) {
                        land += 1;
                    }
                    s2 += (lap[k] as f64).powi(2);
                }
            }
            if land * 2 < w * w {
                continue;
            }
            wins.push((x0, z0, (s2 / (w * w) as f64).sqrt()));
        }
    }
    let rms: Vec<f32> = wins.iter().map(|w| w.2 as f32).collect();
    let floor = 0.05 * quantile(&rms, 0.9) as f64;
    let half = (w / 2) as i64;
    let mut best = 0.0f64;
    for &(x0, z0, rm) in &wins {
        if rm <= floor || rm < 1e-9 {
            continue;
        }
        r.windows_checked += 1;
        let mut mean = 0.0;
        for j in z0..z0 + w {
            for i in x0..x0 + w {
                mean += lap[j * nx + i] as f64;
            }
        }
        mean /= (w * w) as f64;
        let mut a = vec![C::default(); p * p];
        for j in 0..w {
            for i in 0..w {
                a[j * p + i].re = (lap[(z0 + j) * nx + x0 + i] as f64 - mean) * hann[i] * hann[j];
            }
        }
        let ac = autocorr(&mut a, p);
        let r0 = ac[0];
        if r0 <= 0.0 {
            continue;
        }
        let idx = |dx: i64, dz: i64| (dz.rem_euclid(p as i64) as usize) * p + dx.rem_euclid(p as i64) as usize;
        let val = |dx: i64, dz: i64| -> Option<f64> {
            let wv = wr[idx(dx, dz)] / wr[0];
            if wv < 0.25 {
                return None;
            }
            Some(ac[idx(dx, dz)] / r0 / wv)
        };
        // Central lobe: lags reachable from 0 through values above 5% of the peak (a saddle at
        // zero, as between the bumps of a grid, separates the repeats from the lobe).
        let side = (2 * half + 1) as usize;
        let mut lobe = vec![false; side * side];
        let li = |dx: i64, dz: i64| ((dz + half) as usize) * side + (dx + half) as usize;
        let mut stack = vec![(0i64, 0i64)];
        lobe[li(0, 0)] = true;
        while let Some((dx, dz)) = stack.pop() {
            for (ex, ez) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let (qx, qz) = (dx + ex, dz + ez);
                if qx.abs() > half || qz.abs() > half || lobe[li(qx, qz)] {
                    continue;
                }
                if ac[idx(qx, qz)] > 0.05 * r0 {
                    lobe[li(qx, qz)] = true;
                    stack.push((qx, qz));
                }
            }
        }
        let mut maxima: Vec<(f64, i64, i64)> = Vec::new();
        // Half plane only: the autocorrelation is symmetric.
        for dz in 0..=half {
            for dx in -half..=half {
                if dz == 0 && dx <= 0 {
                    continue;
                }
                if ((dx * dx + dz * dz) as f64).sqrt() < o.min_lag as f64 || lobe[li(dx, dz)] {
                    continue;
                }
                let Some(v) = val(dx, dz) else { continue };
                let mut is_max = true;
                'n: for ez in -1..=1 {
                    for ex in -1..=1 {
                        if (ex, ez) == (0, 0) {
                            continue;
                        }
                        if ac[idx(dx + ex, dz + ez)] / r0 > ac[idx(dx, dz)] / r0 + 1e-12 {
                            is_max = false;
                            break 'n;
                        }
                    }
                }
                if is_max {
                    // The taper correction can push far lags past 1; a perfect repeat is 1.
                    maxima.push((v.min(1.0), dx, dz));
                }
            }
        }
        // Report the fundamental: the shortest repeat within 85% of the strongest (a grid also
        // repeats at sums of its base lags).
        let vmax = maxima.iter().map(|m| m.0).fold(0.0, f64::max);
        let top = maxima.iter().filter(|m| m.0 >= 0.85 * vmax).min_by_key(|m| m.1 * m.1 + m.2 * m.2).copied();
        if let Some((_, dx, dz)) = top {
            let v = vmax;
            best = best.max(v);
            if v >= o.periodic_max {
                let ang = (dz as f64).atan2(dx as f64).to_degrees().rem_euclid(180.0);
                r.periodic.push(PeriodicHit { x0, z0, side: w, strength: v, lag: (dx, dz), wavelength_m: ((dx * dx + dz * dz) as f64).sqrt() * f.cell, direction_deg: ang });
            }
        }
    }
    r.periodic.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    r.periodic_max = best;
    r.periodic_pass = r.periodic.is_empty();
}

/// Circular autocorrelation of a zero-padded p x p grid (real part), via |FFT|^2.
fn autocorr(a: &mut [C], p: usize) -> Vec<f64> {
    fft2(a, p, p, false);
    for c in a.iter_mut() {
        *c = C::new(c.norm2(), 0.0);
    }
    fft2(a, p, p, true);
    a.iter().map(|c| c.re).collect()
}

// ---------- (b) straight lines ----------

fn lines(f: &Field, sea: Option<f64>, o: &Opts, r: &mut Report) {
    let (nx, nz) = (f.nx, f.nz);
    let min_cells = o.line_min_m.map(|m| m / f.cell).unwrap_or(60.0).max(4.0);
    r.line_min_m = min_cells * f.cell;
    r.lines_pass = true;
    if nx < 8 || nz < 8 {
        return;
    }
    let diag = ((nx * nx + nz * nz) as f64).sqrt();
    let axes: [(i64, i64); 4] = [(1, 0), (0, 1), (1, 1), (1, -1)];
    let valid = |i: usize, j: usize| i >= 2 && j >= 2 && i + 2 < nx && j + 2 < nz && sea.is_none_or(|s| f.h[j * nx + i] as f64 > s);
    for (scale, factor) in [(o.line_smooth.max(0.5), 1.0), (3.0 * o.line_smooth.max(0.5), 3.0)] {
        // A broad feature must run proportionally longer to count as straight.
        let min_cells = min_cells * factor;
        let hs = blur(&f.h, nx, nz, scale);
        // Band-pass: curvature at this scale minus the curvature of the broad landform under it,
        // so a narrow trench still stands out where it crosses a big ridge.
        let broad = blur(&f.h, nx, nz, 4.0 * scale);
        // Band-passed heights: this scale's relief with the broad landform taken away.
        let hb: Vec<f32> = hs.iter().zip(&broad).map(|(a, b)| a - b).collect();
        let lap = laplacian(&hb, nx, nz);
        let mut hb_land: Vec<f32> = Vec::new();
        for j in 0..nz {
            for i in 0..nx {
                if valid(i, j) {
                    hb_land.push(hb[j * nx + i].abs());
                }
            }
        }
        // A floor or crest must stand out by a quarter of the typical band-passed relief.
        let eps = 0.25 * quantile(&hb_land, 0.5) as f64;
        let side = (2.0 * scale).max(2.0);
        let mut mags: Vec<f32> = Vec::new();
        for j in 0..nz {
            for i in 0..nx {
                if valid(i, j) {
                    mags.push(lap[j * nx + i].abs());
                }
            }
        }
        let t = quantile(&mags, o.line_quantile).max(1e-6);
        for (kind, sign) in [("ridge", -1.0f32), ("gully", 1.0f32)] {
            let mut pts: Vec<(usize, usize)> = Vec::new();
            for j in 0..nz {
                for i in 0..nx {
                    if !valid(i, j) {
                        continue;
                    }
                    let v = sign * lap[j * nx + i];
                    if v <= t {
                        continue;
                    }
                    let at = |di: i64, dj: i64| sign * lap[(j as i64 + dj) as usize * nx + (i as i64 + di) as usize];
                    if axes.iter().any(|&(a, b)| v >= at(a, b) && v >= at(-a, -b)) {
                        pts.push((i, j));
                    }
                }
            }
            // Hough accumulator: theta in half-degree steps, rho in cells.
            let nt = 360usize;
            let nr = (2.0 * diag).ceil() as usize + 1;
            let trig: Vec<(f64, f64)> = (0..nt).map(|k| ((k as f64 * 0.5).to_radians().cos(), (k as f64 * 0.5).to_radians().sin())).collect();
            let mut acc = vec![0u32; nt * nr];
            for &(i, j) in &pts {
                for (k, &(c, s)) in trig.iter().enumerate() {
                    let rho = i as f64 * c + j as f64 * s + diag;
                    acc[k * nr + rho.round() as usize] += 1;
                }
            }
            let need = (0.5 * min_cells).max(8.0) as u32;
            let mut peaks: Vec<(u32, usize, usize)> = Vec::new();
            for k in 0..nt {
                for q in 0..nr {
                    let v = acc[k * nr + q];
                    if v < need {
                        continue;
                    }
                    let mut is_max = true;
                    'n: for dk in -2i64..=2 {
                        for dq in -2i64..=2 {
                            if dk == 0 && dq == 0 {
                                continue;
                            }
                            let kk = (k as i64 + dk).rem_euclid(nt as i64) as usize;
                            let qq = q as i64 + dq;
                            if qq < 0 || qq >= nr as i64 {
                                continue;
                            }
                            let u = acc[kk * nr + qq as usize];
                            if u > v || (u == v && (dk, dq) < (0, 0)) {
                                is_max = false;
                                break 'n;
                            }
                        }
                    }
                    if is_max {
                        peaks.push((v, k, q));
                    }
                }
            }
            peaks.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            peaks.truncate(80);
            for &(_, k, q) in &peaks {
                let (mut c, mut s) = trig[k];
                let mut rho = q as f64 - diag;
                // Refine the Hough line: total least squares on the candidates near it, twice.
                for _ in 0..2 {
                    let near: Vec<(f64, f64)> = pts.iter().map(|&(i, j)| (i as f64, j as f64)).filter(|&(x, z)| (x * c + z * s - rho).abs() <= 1.5).collect();
                    if near.len() < 3 {
                        break;
                    }
                    let n = near.len() as f64;
                    let (mx, mz) = (near.iter().map(|p| p.0).sum::<f64>() / n, near.iter().map(|p| p.1).sum::<f64>() / n);
                    let (mut sxx, mut szz, mut sxz) = (0.0, 0.0, 0.0);
                    for &(x, z) in &near {
                        sxx += (x - mx) * (x - mx);
                        szz += (z - mz) * (z - mz);
                        sxz += (x - mx) * (z - mz);
                    }
                    // Direction of largest spread; the normal is perpendicular to it.
                    let a = 0.5 * (2.0 * sxz).atan2(sxx - szz);
                    let (nc, ns) = (-a.sin(), a.cos());
                    let (nc, ns) = if nc * c + ns * s < 0.0 { (-nc, -ns) } else { (nc, ns) };
                    c = nc;
                    s = ns;
                    rho = mx * c + mz * s;
                }
                let (px, pz) = (rho * c, rho * s);
                let (dx, dz) = (-s, c);
                let stepl = 0.5;
                let mut tpos = -diag;
                let mut run_start: Option<f64> = None;
                let mut last_hit = 0.0;
                let mut hits_in_run = 0usize;
                let mut best: Option<(f64, f64, usize)> = None;
                let close = |start: f64, end: f64, n: usize, best: &mut Option<(f64, f64, usize)>| {
                    if best.is_none_or(|b| end - start > b.1 - b.0) {
                        *best = Some((start, end, n));
                    }
                };
                while tpos <= diag {
                    let (x, z) = (px + dx * tpos, pz + dz * tpos);
                    // On the feature: the line (or a point within a cell of it) is a valley floor
                    // (ridge crest) across the line direction in the band-passed heights.
                    let on = {
                        let at = |u: f64| bilinear(&hb, nx, nz, x + c * u, z + s * u) * -(sign as f64);
                        let mid = at(0.0).max(at(-1.0)).max(at(1.0));
                        x >= 1.0 && z >= 1.0 && x <= (nx - 2) as f64 && z <= (nz - 2) as f64 && valid(x.round() as usize, z.round() as usize) && mid > at(side) + eps && mid > at(-side) + eps
                    };
                    if on {
                        if run_start.is_none() {
                            run_start = Some(tpos);
                            hits_in_run = 0;
                        }
                        last_hit = tpos;
                        hits_in_run += 1;
                    } else if let Some(st) = run_start {
                        if tpos - last_hit > o.line_gap {
                            close(st, last_hit, hits_in_run, &mut best);
                            run_start = None;
                        }
                    }
                    tpos += stepl;
                }
                if let Some(st) = run_start {
                    close(st, last_hit, hits_in_run, &mut best);
                }
                let Some((t0, t1, n)) = best else { continue };
                let len = t1 - t0;
                if len < min_cells {
                    continue;
                }
                let cover = n as f64 * stepl / len.max(1e-9);
                let a = (px + dx * t0, pz + dz * t0);
                let b = (px + dx * t1, pz + dz * t1);
                let ang = dz.atan2(dx).to_degrees().rem_euclid(180.0);
                // Same feature as a kept line (rims and floor of one trench, a neighbouring theta)?
                let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                let dup = r.lines.iter().any(|l| {
                    let da = (l.angle_deg - ang).abs();
                    let da = da.min(180.0 - da);
                    da < 10.0 && seg_dist(mid, l.a, l.b) < 4.0
                });
                if !dup {
                    r.lines.push(LineHit { kind, a, b, length_m: len * f.cell, angle_deg: ang, cover });
                }
            }
        }
    }
    r.lines.sort_by(|a, b| b.length_m.total_cmp(&a.length_m));
    r.longest_line_m = r.lines.first().map(|l| l.length_m).unwrap_or(0.0);
    r.lines_pass = r.lines.is_empty();
}

fn seg_dist(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dz) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dz * dz;
    let t = if l2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dz) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dz)
}

// ---------- (c) coast ----------

fn coast(f: &Field, sea: f64, o: &Opts) -> CoastReport {
    let (nx, nz) = (f.nx, f.nz);
    let s32 = sea as f32;
    let sm = blur(&f.h, nx, nz, 2.0);
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for j in 0..nz {
        for i in 0..nx {
            let a = f.h[j * nx + i];
            if i + 1 < nx {
                let b = f.h[j * nx + i + 1];
                if (a > s32) != (b > s32) {
                    pts.push((i as f64 + ((s32 - a) / (b - a)) as f64, j as f64));
                }
            }
            if j + 1 < nz {
                let b = f.h[(j + 1) * nx + i];
                if (a > s32) != (b > s32) {
                    pts.push((i as f64, j as f64 + ((s32 - a) / (b - a)) as f64));
                }
            }
        }
    }
    let maxc = o.coast_max_m / f.cell;
    let step = 0.25;
    let inside = |x: f64, z: f64| x >= 0.0 && z >= 0.0 && x <= (nx - 1) as f64 && z <= (nz - 1) as f64;
    let mut samples = Vec::new();
    for &(x, z) in &pts {
        let gx = (bilinear(&sm, nx, nz, x + 0.5, z) - bilinear(&sm, nx, nz, x - 0.5, z)) / f.cell;
        let gz = (bilinear(&sm, nx, nz, x, z + 0.5) - bilinear(&sm, nx, nz, x, z - 0.5)) / f.cell;
        let g = gx.hypot(gz);
        if g < 1e-6 {
            continue;
        }
        let (ux, uz) = (gx / g, gz / g);
        // Up the slope to sea + beach height.
        let mut beach = None;
        let mut s = step;
        while s <= maxc {
            let (px, pz) = (x + ux * s, z + uz * s);
            if !inside(px, pz) {
                break;
            }
            let h = bilinear(&f.h, nx, nz, px, pz);
            if h > sea + o.beach_h || (s > 1.0 && h <= sea) {
                beach = Some(s);
                break;
            }
            s += step;
        }
        let beach = match beach {
            Some(b) => b,
            None if s > maxc => maxc,
            None => continue,
        };
        let mut shallow = None;
        let mut s = step;
        while s <= maxc {
            let (px, pz) = (x - ux * s, z - uz * s);
            if !inside(px, pz) {
                break;
            }
            let h = bilinear(&f.h, nx, nz, px, pz);
            if h < sea - o.shallow_d || (s > 1.0 && h > sea) {
                shallow = Some(s);
                break;
            }
            s += step;
        }
        let shallow = match shallow {
            Some(b) => b,
            None if s > maxc => maxc,
            None => continue,
        };
        samples.push(CoastSample { x, z, beach_m: beach * f.cell, shallow_m: shallow * f.cell });
    }
    // Segments: square tiles of the segment length.
    let side = (o.segment_m / f.cell).max(4.0);
    let tx = (nx as f64 / side).ceil() as usize;
    let tz = (nz as f64 / side).ceil() as usize;
    let mut bins: Vec<Vec<usize>> = vec![Vec::new(); tx * tz];
    for (k, s) in samples.iter().enumerate() {
        let (a, b) = (((s.x / side) as usize).min(tx - 1), ((s.z / side) as usize).min(tz - 1));
        bins[b * tx + a].push(k);
    }
    let need = ((0.5 * side) as usize).max(8);
    let cv = |v: &[f64]| -> (f64, Option<f64>) {
        let n = v.len() as f64;
        let m = v.iter().sum::<f64>() / n;
        let sd = (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / n).sqrt();
        (m, if m >= 0.25 * f.cell { Some(sd / m) } else { None })
    };
    let mut segments = Vec::new();
    for b in 0..tz {
        for a in 0..tx {
            let ids = &bins[b * tx + a];
            if ids.len() < need {
                continue;
            }
            let be: Vec<f64> = ids.iter().map(|&k| samples[k].beach_m).collect();
            let sh: Vec<f64> = ids.iter().map(|&k| samples[k].shallow_m).collect();
            let (bm, bcv) = cv(&be);
            let (sm_, scv) = cv(&sh);
            segments.push(Segment {
                x0: a as f64 * side,
                z0: b as f64 * side,
                side,
                samples: ids.len(),
                beach_mean_m: bm,
                beach_cv: bcv,
                shallow_mean_m: sm_,
                shallow_cv: scv,
                even_beach: bcv.is_some_and(|c| c < o.coast_cv_min),
                even_shallow: scv.is_some_and(|c| c < o.coast_cv_min),
            });
        }
    }
    let med = |v: Vec<f64>| -> Option<f64> {
        if v.is_empty() {
            return None;
        }
        let mut v = v;
        v.sort_by(|a, b| a.total_cmp(b));
        Some(v[v.len() / 2])
    };
    let nseg = segments.len().max(1) as f64;
    let share_b = segments.iter().filter(|s| s.even_beach).count() as f64 / nseg;
    let share_s = segments.iter().filter(|s| s.even_shallow).count() as f64 / nseg;
    CoastReport {
        sea_level: sea,
        median_beach_cv: med(segments.iter().filter_map(|s| s.beach_cv).collect()),
        median_shallow_cv: med(segments.iter().filter_map(|s| s.shallow_cv).collect()),
        share_even_beach: share_b,
        share_even_shallow: share_s,
        pass: segments.is_empty() || (share_b < o.coast_even_share && share_s < o.coast_even_share),
        samples,
        segments,
    }
}

// ---------- (d) relief on one scale ----------

/// Up to `max` evenly spaced tile starts covering 0..=span with about half-tile overlap.
fn tile_starts(span: usize, step: usize, max: usize) -> Vec<usize> {
    let n = (span.div_ceil(step.max(1)) + 1).clamp(1, max);
    if n == 1 {
        return vec![span / 2];
    }
    (0..n).map(|i| (i * span + (n - 1) / 2) / (n - 1)).collect()
}

fn scale(f: &Field, o: &Opts) -> ScaleReport {
    let mut r = ScaleReport { peak_pass: true, slope_pass: true, ..Default::default() };
    let m = f.nx.min(f.nz);
    if m < 128 {
        r.skipped = Some(format!("field is {m} cells on its short side; the scale check needs 128"));
        return r;
    }
    // Largest power of two up to half the short side, capped at 256: at least 3 x 3 overlapping
    // tiles are averaged, since one tile leaves the widest bands with a few dozen samples and a
    // pure power law can then show a false 2x peak.
    let t = (1usize << (usize::BITS - 1 - (m / 2).leading_zeros())).min(256);
    r.tile = t;
    let hann: Vec<f64> = (0..t).map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * (i as f64 + 0.5) / t as f64).cos()).collect();
    let c0 = (t as f64 - 1.0) / 2.0;
    let sxx: f64 = (0..t).map(|i| (i as f64 - c0).powi(2)).sum::<f64>() * t as f64;
    let mut acc = vec![0.0f64; t * t];
    let mut ss = 0.0f64;
    let mut buf = vec![C::default(); t * t];
    let xs = tile_starts(f.nx - t, t / 2, 24);
    let zs = tile_starts(f.nz - t, t / 2, 24);
    for &z0 in &zs {
        for &x0 in &xs {
            // Remove the tile's plane (least squares) so a regional tilt does not leak into every band.
            let (mut mean, mut ax, mut az) = (0.0f64, 0.0f64, 0.0f64);
            for j in 0..t {
                for i in 0..t {
                    let v = f.h[(z0 + j) * f.nx + x0 + i] as f64;
                    mean += v;
                    ax += v * (i as f64 - c0);
                    az += v * (j as f64 - c0);
                }
            }
            mean /= (t * t) as f64;
            ax /= sxx;
            az /= sxx;
            for j in 0..t {
                for i in 0..t {
                    let v = f.h[(z0 + j) * f.nx + x0 + i] as f64 - mean - ax * (i as f64 - c0) - az * (j as f64 - c0);
                    ss += v * v;
                    buf[j * t + i] = C::new(v * hann[i] * hann[j], 0.0);
                }
            }
            fft2(&mut buf, t, t, false);
            for (a, c) in acc.iter_mut().zip(&buf) {
                *a += c.norm2();
            }
            r.tiles += 1;
        }
    }
    r.relief_rms_m = (ss / (r.tiles * t * t) as f64).sqrt();
    if r.relief_rms_m < 0.1 {
        r.skipped = Some(format!("relief is {:.3} m RMS after removing the regional slope; too flat to judge", r.relief_rms_m));
        return r;
    }
    // Half-octave bands from 2 cycles per tile up to t/4 (finer bands sit near the grid limit,
    // where resampling and interpolation smooth every field alike).
    let mut edges = Vec::new();
    let mut e = 2.0f64;
    while e <= t as f64 / 4.0 + 1e-9 {
        edges.push(e);
        e *= std::f64::consts::SQRT_2;
    }
    let nb = edges.len() - 1;
    let mut energy = vec![0.0f64; nb];
    let fq = |i: usize| if i <= t / 2 { i as f64 } else { i as f64 - t as f64 };
    for j in 0..t {
        for i in 0..t {
            let k = fq(i).hypot(fq(j));
            if k < edges[0] || k >= edges[nb] {
                continue;
            }
            let b = (((k.log2() - 1.0) * 2.0).floor() as usize).min(nb - 1);
            energy[b] += acc[j * t + i];
        }
    }
    let total: f64 = energy.iter().sum();
    if total <= 0.0 || energy.iter().any(|&v| v <= 0.0) {
        r.skipped = Some("no relief energy in some scale band".into());
        return r;
    }
    let kc: Vec<f64> = (0..nb).map(|b| (edges[b] * edges[b + 1]).sqrt()).collect();
    let l: Vec<f64> = energy.iter().map(|v| v.log2()).collect();
    r.bands = (0..nb).map(|b| ScaleBand { wavelength_m: t as f64 / kc[b] * f.cell, share: energy[b] / total }).collect();
    // Peak: a band against the bands one octave (two half-octaves) either side. A power law gives 0.
    let (mut best, mut at) = (f64::MIN, 0usize);
    for b in 2..nb.saturating_sub(2) {
        let p = l[b] - 0.5 * (l[b - 2] + l[b + 2]);
        if p > best {
            best = p;
            at = b;
        }
    }
    if best > f64::MIN {
        r.peak_ratio = best.exp2();
        r.peak_wavelength_m = r.bands[at].wavelength_m;
        r.peak_pass = r.peak_ratio < o.scale_peak_max;
    }
    // Slope: band energy grows as k^(2 - slope) for power density k^-slope in two dimensions.
    let lk: Vec<f64> = kc.iter().map(|k| k.log2()).collect();
    let (mk, ml) = (lk.iter().sum::<f64>() / nb as f64, l.iter().sum::<f64>() / nb as f64);
    let num: f64 = lk.iter().zip(&l).map(|(a, b)| (a - mk) * (b - ml)).sum();
    let den: f64 = lk.iter().map(|a| (a - mk).powi(2)).sum();
    r.slope = 2.0 - num / den;
    r.slope_pass = r.slope >= o.scale_slope_min;
    r
}

// ---------- output ----------

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub fn report_json(f: &Field, r: &Report, o: &Opts) -> Value {
    let w = |gx: f64, gz: f64| {
        let (x, z) = f.to_world(gx, gz);
        json!([r3(x), r3(z)])
    };
    let periodic: Vec<Value> = r
        .periodic
        .iter()
        .take(50)
        .map(|p| {
            json!({"window_center": w(p.x0 as f64 + p.side as f64 / 2.0, p.z0 as f64 + p.side as f64 / 2.0), "window_cells": [p.x0, p.z0, p.side], "strength": r3(p.strength), "wavelength_m": r3(p.wavelength_m), "direction_deg": r3(p.direction_deg), "lag_cells": [p.lag.0, p.lag.1]})
        })
        .collect();
    let lines: Vec<Value> = r
        .lines
        .iter()
        .take(50)
        .map(|l| json!({"kind": l.kind, "from": w(l.a.0, l.a.1), "to": w(l.b.0, l.b.1), "length_m": r3(l.length_m), "angle_deg": r3(l.angle_deg), "cover": r3(l.cover)}))
        .collect();
    let coast = match &r.coast {
        None => json!({"skipped": "no sea level: give --sea or seaLevel in the header"}),
        Some(c) => {
            let segs: Vec<Value> = c
                .segments
                .iter()
                .map(|s| {
                    json!({"center": w(s.x0 + s.side / 2.0, s.z0 + s.side / 2.0), "samples": s.samples, "beach_mean_m": r3(s.beach_mean_m), "beach_cv": s.beach_cv.map(r3), "shallow_mean_m": r3(s.shallow_mean_m), "shallow_cv": s.shallow_cv.map(r3), "even_beach": s.even_beach, "even_shallow": s.even_shallow})
                })
                .collect();
            json!({"pass": c.pass, "sea_level": c.sea_level, "samples": c.samples.len(), "segments_checked": c.segments.len(), "median_beach_cv": c.median_beach_cv.map(r3), "median_shallow_cv": c.median_shallow_cv.map(r3), "share_even_beach": r3(c.share_even_beach), "share_even_shallow": r3(c.share_even_shallow), "segments": segs})
        }
    };
    let s = &r.scale;
    let scale = match &s.skipped {
        Some(why) => json!({"pass": true, "skipped": why}),
        None => json!({
            "pass": s.pass(),
            "tile_cells": s.tile,
            "tiles": s.tiles,
            "relief_rms_m": r3(s.relief_rms_m),
            "peak_pass": s.peak_pass,
            "peak_ratio": r3(s.peak_ratio),
            "peak_wavelength_m": r3(s.peak_wavelength_m),
            "slope_pass": s.slope_pass,
            "spectral_slope": r3(s.slope),
            "bands": s.bands.iter().map(|b| json!({"wavelength_m": r3(b.wavelength_m), "energy_share": r3(b.share)})).collect::<Vec<_>>(),
        }),
    };
    json!({
        "gaw_terrain_artifacts": 1,
        "pass": r.pass(),
        "grid": f.header_json(),
        "thresholds": {"window_cells": o.window, "periodic_max": o.periodic_max, "min_lag_cells": o.min_lag, "line_min_m": r3(r.line_min_m), "line_quantile": o.line_quantile, "line_gap_cells": o.line_gap, "beach_h_m": o.beach_h, "shallow_d_m": o.shallow_d, "segment_m": o.segment_m, "coast_cv_min": o.coast_cv_min, "coast_even_share": o.coast_even_share, "scale_peak_max": o.scale_peak_max, "scale_slope_min": o.scale_slope_min},
        "periodic": {"pass": r.periodic_pass, "windows_checked": r.windows_checked, "max_strength": r3(r.periodic_max), "findings": r.periodic.len(), "top": periodic},
        "lines": {"pass": r.lines_pass, "findings": r.lines.len(), "longest_m": r3(r.longest_line_m), "top": lines},
        "coast": coast,
        "scale": scale,
    })
}

/// Hillshade with every finding marked: periodic windows in yellow (strength label), straight
/// ridges in red and gullies in blue, coast samples as dots colored by beach width, too-even
/// coast segments boxed in magenta.
pub fn overlay(f: &Field, r: &Report, scale: usize) -> Canvas {
    let s = scale as f64;
    let mut c = shade(f, &ShadeOpts { scale, contour: 0.0, ..Default::default() });
    if let Some(co) = &r.coast {
        let mx = co.samples.iter().map(|p| p.beach_m).fold(1e-9, f64::max);
        for p in &co.samples {
            let t = (p.beach_m / mx).clamp(0.0, 1.0);
            let (x, y) = px(f, p.x, p.z, s);
            c.dot(x, y, (s / 2.0).max(1.0), [(255.0 * t) as u8, (255.0 * (1.0 - t)) as u8, 255]);
        }
        for g in co.segments.iter().filter(|g| g.even_beach || g.even_shallow) {
            let (x0, y0, x1, y1) = box_px(f, g.x0, g.z0, g.side, s);
            c.rect(x0, y0, x1, y1, [230, 0, 230], 2);
            let cv = g.beach_cv.unwrap_or(0.0).min(g.shallow_cv.unwrap_or(9.0));
            c.text(x0 + 4, y0 + 4, &format!("CV {cv:.2}"), 1, [150, 0, 150]);
        }
    }
    for p in r.periodic.iter().take(40) {
        let (x0, y0, x1, y1) = box_px(f, p.x0 as f64, p.z0 as f64, p.side as f64, s);
        c.rect(x0, y0, x1, y1, [240, 200, 0], 2);
        c.text(x0 + 4, y0 + 4, &format!("P{:.2} {:.0}M", p.strength, p.wavelength_m), 1, [120, 90, 0]);
    }
    for l in &r.lines {
        let col = if l.kind == "ridge" { [220, 20, 20] } else { [20, 60, 230] };
        let (ax, ay) = px(f, l.a.0, l.a.1, s);
        let (bx, by) = px(f, l.b.0, l.b.1, s);
        c.line(ax, ay, bx, by, col, 3);
        c.text(ax as i64 + 4, ay as i64 + 4, &format!("{:.0}M", l.length_m), 1, col);
    }
    decorate(&mut c, f, s);
    let verdict = if r.pass() { "PASS" } else { "FAIL" };
    let sc = &r.scale;
    let scale = if sc.skipped.is_some() {
        "-"
    } else if !sc.peak_pass {
        "ONE BAND"
    } else if !sc.slope_pass {
        "TOO FINE"
    } else {
        "OK"
    };
    let head = format!("{verdict}  PERIODIC {}  LINES {}  COAST {}  SCALE {scale}", r.periodic.len(), r.lines.len(), r.coast.as_ref().map(|c| if c.pass { "OK".to_string() } else { "EVEN".to_string() }).unwrap_or_else(|| "-".into()));
    c.text(6, 6, &head, 2, if r.pass() { [0, 120, 0] } else { [180, 0, 0] });
    c
}
