//! Heights along a polyline (world coordinates) and cross-sections perpendicular to it, with a
//! simple shape call per cross-section (crown, swale, side slope, flat) and a plot.
use super::draw::{shade, Canvas, ShadeOpts};
use super::field::Field;
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct Opts {
    /// Sample spacing along the line and across it (meters). None: half a cell.
    pub step_m: Option<f64>,
    /// Distance between cross-sections (meters); 0 turns them off.
    pub cross_step_m: f64,
    /// Cross-section half-width (meters).
    pub half_width_m: f64,
    /// Height difference (meters) that counts as a crown or a swale.
    pub tol_m: f64,
}

impl Default for Opts {
    fn default() -> Opts {
        Opts { step_m: None, cross_step_m: 20.0, half_width_m: 40.0, tol_m: 0.25 }
    }
}

#[derive(Clone, Debug)]
pub struct Point {
    pub s: f64,
    pub x: f64,
    pub z: f64,
    pub h: f64,
}

#[derive(Clone, Debug)]
pub struct Cross {
    pub s: f64,
    pub x: f64,
    pub z: f64,
    /// Unit vector toward positive offsets (left of the walking direction is negative).
    pub dir: (f64, f64),
    /// (offset, height); offsets outside the grid are left out.
    pub samples: Vec<(f64, f64)>,
    pub center_h: f64,
    pub max_h: f64,
    pub max_offset: f64,
    pub min_h: f64,
    pub min_offset: f64,
    pub left_slope_deg: f64,
    pub right_slope_deg: f64,
    pub shape: &'static str,
}

#[derive(Clone, Debug)]
pub struct Section {
    pub line: Vec<(f64, f64)>,
    pub profile: Vec<Point>,
    pub crosses: Vec<Cross>,
}

/// Parses `x1,z1;x2,z2[;...]`.
pub fn parse_line(s: &str) -> Result<Vec<(f64, f64)>, String> {
    let mut out = Vec::new();
    for part in s.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let v: Vec<&str> = part.split(',').map(str::trim).collect();
        if v.len() != 2 {
            return Err(format!("--line point `{part}`: want x,z"));
        }
        let x = v[0].parse::<f64>().map_err(|e| format!("--line `{part}`: {e}"))?;
        let z = v[1].parse::<f64>().map_err(|e| format!("--line `{part}`: {e}"))?;
        out.push((x, z));
    }
    if out.len() < 2 {
        return Err("--line needs at least two points: x1,z1;x2,z2".into());
    }
    Ok(out)
}

fn walk(line: &[(f64, f64)], step: f64) -> Vec<(f64, f64, f64, (f64, f64))> {
    // (s, x, z, unit direction) every `step` along the polyline, ends included.
    let mut out = Vec::new();
    let mut s0 = 0.0;
    for (k, w) in line.windows(2).enumerate() {
        let (dx, dz) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
        let len = dx.hypot(dz);
        if len <= 0.0 {
            continue;
        }
        let d = (dx / len, dz / len);
        let n = (len / step).ceil() as usize;
        let last = k + 2 == line.len();
        for t in 0..n + usize::from(last) {
            let u = (t as f64 * step).min(len);
            out.push((s0 + u, w[0].0 + d.0 * u, w[0].1 + d.1 * u, d));
        }
        s0 += len;
    }
    out
}

pub fn section(f: &Field, line: &[(f64, f64)], o: &Opts) -> Result<Section, String> {
    let step = o.step_m.unwrap_or(f.cell / 2.0).max(1e-6);
    let pts = walk(line, step);
    let mut profile = Vec::new();
    for &(s, x, z, _) in &pts {
        if f.inside_world(x, z) {
            profile.push(Point { s, x, z, h: f.sample_world(x, z) });
        }
    }
    if profile.is_empty() {
        return Err("the line does not cross the grid (coordinates are world meters, not cells)".into());
    }
    let mut crosses = Vec::new();
    if o.cross_step_m > 0.0 && o.half_width_m > 0.0 {
        let total = pts.last().map(|p| p.0).unwrap_or(0.0);
        let mut next = 0.0;
        for &(s, x, z, d) in &pts {
            if s + 1e-9 < next {
                continue;
            }
            next += o.cross_step_m;
            if s > total + 1e-9 || !f.inside_world(x, z) {
                continue;
            }
            // Positive offsets to the right of the walking direction on a north-up map
            // (x right, z up).
            let dir = (d.1, -d.0);
            let n = (o.half_width_m / step).round() as i64;
            let mut samples = Vec::new();
            for t in -n..=n {
                let off = t as f64 * step;
                let (px, pz) = (x + dir.0 * off, z + dir.1 * off);
                if f.inside_world(px, pz) {
                    samples.push((off, f.sample_world(px, pz)));
                }
            }
            if samples.len() < 3 {
                continue;
            }
            let center_h = f.sample_world(x, z);
            let (mut max_h, mut max_offset, mut min_h, mut min_offset) = (f64::NEG_INFINITY, 0.0, f64::INFINITY, 0.0);
            for &(off, h) in &samples {
                if h > max_h {
                    max_h = h;
                    max_offset = off;
                }
                if h < min_h {
                    min_h = h;
                    min_offset = off;
                }
            }
            let (l, r) = (samples[0], *samples.last().unwrap());
            let slope = |a: (f64, f64)| ((center_h - a.1) / a.0.abs().max(1e-9)).atan().to_degrees();
            let rel = center_h - (l.1 + r.1) / 2.0;
            let shape = if rel > o.tol_m && center_h > l.1 && center_h > r.1 {
                "crown"
            } else if rel < -o.tol_m && center_h < l.1 && center_h < r.1 {
                "swale"
            } else if (l.1 - r.1).abs() > o.tol_m {
                "side-slope"
            } else {
                "flat"
            };
            crosses.push(Cross { s, x, z, dir, center_h, max_h, max_offset, min_h, min_offset, left_slope_deg: slope(l), right_slope_deg: slope(r), shape, samples });
        }
    }
    Ok(Section { line: line.to_vec(), profile, crosses })
}

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub fn report_json(f: &Field, sec: &Section, o: &Opts) -> Value {
    let p = &sec.profile;
    let (mut top, mut low) = (&p[0], &p[0]);
    let mut max_grade = 0.0f64;
    for w in p.windows(2) {
        if w[1].h > top.h {
            top = &w[1];
        }
        if w[1].h < low.h {
            low = &w[1];
        }
        let ds = w[1].s - w[0].s;
        if ds > 0.0 {
            max_grade = max_grade.max(((w[1].h - w[0].h) / ds).abs());
        }
    }
    if p[0].h > top.h {
        top = &p[0];
    }
    let (first, last) = (&p[0], p.last().unwrap());
    let len = last.s - first.s;
    json!({
        "gaw_terrain_section": 1,
        "grid": f.header_json(),
        "line": sec.line.iter().map(|q| json!([q.0, q.1])).collect::<Vec<_>>(),
        "options": {"step_m": o.step_m.unwrap_or(f.cell / 2.0), "cross_step_m": o.cross_step_m, "half_width_m": o.half_width_m, "tol_m": o.tol_m},
        "profile_summary": {
            "length_m": r3(len),
            "crown": {"h": r3(top.h), "s": r3(top.s), "x": r3(top.x), "z": r3(top.z)},
            "lowest": {"h": r3(low.h), "s": r3(low.s), "x": r3(low.x), "z": r3(low.z)},
            "start_h": r3(first.h), "end_h": r3(last.h),
            "mean_grade_pct": r3(if len > 0.0 { (last.h - first.h) / len * 100.0 } else { 0.0 }),
            "max_grade_pct": r3(max_grade * 100.0),
        },
        "cross_sections": sec.crosses.iter().map(|c| json!({
            "s": r3(c.s), "x": r3(c.x), "z": r3(c.z), "shape": c.shape,
            "center_h": r3(c.center_h), "max_h": r3(c.max_h), "max_offset_m": r3(c.max_offset),
            "min_h": r3(c.min_h), "min_offset_m": r3(c.min_offset), "relief_m": r3(c.max_h - c.min_h),
            "left_slope_deg": r3(c.left_slope_deg), "right_slope_deg": r3(c.right_slope_deg),
            "heights": c.samples.iter().map(|q| json!([r3(q.0), r3(q.1)])).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "profile": p.iter().map(|q| json!([r3(q.s), r3(q.x), r3(q.z), r3(q.h)])).collect::<Vec<_>>(),
    })
}

fn plot_axes(c: &mut Canvas, x0: i64, y0: i64, w: i64, h: i64, title: &str, xr: (f64, f64), yr: (f64, f64), xunit: &str) {
    c.fill(x0, y0, x0 + w, y0 + h, [255, 255, 255], 1.0);
    c.rect(x0, y0, x0 + w, y0 + h, [80, 80, 80], 1);
    // Light grid: 5 divisions each way.
    for k in 1..5 {
        let gx = x0 + w * k / 5;
        let gy = y0 + h * k / 5;
        c.line(gx as f64, y0 as f64, gx as f64, (y0 + h) as f64, [225, 225, 225], 1);
        c.line(x0 as f64, gy as f64, (x0 + w) as f64, gy as f64, [225, 225, 225], 1);
    }
    c.text(x0 + 4, y0 - 12, title, 1, [20, 20, 20]);
    c.text(x0 - 50, y0, &format!("{:.1}", yr.1), 1, [60, 60, 60]);
    c.text(x0 - 50, y0 + h - 7, &format!("{:.1}", yr.0), 1, [60, 60, 60]);
    c.text(x0, y0 + h + 4, &format!("{:.0}", xr.0), 1, [60, 60, 60]);
    let end = format!("{:.0} {xunit}", xr.1);
    c.text(x0 + w - crate::font::width(&end, 1) as i64, y0 + h + 4, &end, 1, [60, 60, 60]);
}

/// Map with the line and cross-section ticks on the left; the long profile and all cross-sections
/// (colored from blue at the start to red at the end) on the right.
pub fn plot(f: &Field, sec: &Section) -> Canvas {
    let map_px = 520usize;
    let scale = ((map_px as f64) / f.nx.max(f.nz) as f64).max(1.0 / 64.0);
    let iscale = scale.ceil().max(1.0) as usize;
    let full = shade(f, &ShadeOpts { scale: iscale, ..Default::default() });
    let (mw, mh) = ((f.nx as f64 * scale) as usize, (f.nz as f64 * scale) as usize);
    let mut map = Canvas::new(mw.max(1), mh.max(1), [0, 0, 0]);
    for y in 0..map.h {
        for x in 0..map.w {
            let sx = ((x as f64 / scale) * iscale as f64) as usize;
            let sy = ((y as f64 / scale) * iscale as f64) as usize;
            let s = (sy.min(full.h - 1) * full.w + sx.min(full.w - 1)) * 4;
            let d = (y * map.w + x) * 4;
            map.rgba[d..d + 4].copy_from_slice(&full.rgba[s..s + 4]);
        }
    }
    let to_px = |x: f64, z: f64| {
        let (gx, gz) = f.to_grid(x, z);
        // North-up, like the shaded map under it.
        ((gx + 0.5) * scale, ((f.nz - 1) as f64 - gz + 0.5) * scale)
    };
    let ncross = sec.crosses.len().max(1);
    let col = |k: usize| {
        let t = if ncross > 1 { k as f64 / (ncross - 1) as f64 } else { 0.0 };
        [(40.0 + 200.0 * t) as u8, 60, (230.0 - 200.0 * t) as u8]
    };
    for (k, c) in sec.crosses.iter().enumerate() {
        let (ax, az) = (c.x + c.dir.0 * c.samples[0].0, c.z + c.dir.1 * c.samples[0].0);
        let e = c.samples.last().unwrap().0;
        let (bx, bz) = (c.x + c.dir.0 * e, c.z + c.dir.1 * e);
        let (p, q) = (to_px(ax, az), to_px(bx, bz));
        map.line(p.0, p.1, q.0, q.1, col(k), 1);
    }
    for w in sec.line.windows(2) {
        let (p, q) = (to_px(w[0].0, w[0].1), to_px(w[1].0, w[1].1));
        map.line(p.0, p.1, q.0, q.1, [230, 20, 20], 2);
    }
    let s0 = to_px(sec.line[0].0, sec.line[0].1);
    map.dot(s0.0, s0.1, 4.0, [255, 255, 255]);
    map.text(s0.0 as i64 + 6, s0.1 as i64 - 4, "START", 1, [20, 20, 20]);

    let (pw, ph) = (760i64, 260i64);
    let width = map.w + 80 + pw as usize + 40;
    let height = (map.h + 40).max(2 * ph as usize + 140);
    let mut c = Canvas::new(width, height, [242, 242, 238]);
    c.blit(&map, 20, 30);
    c.text(20, 10, "SECTION MAP", 1, [20, 20, 20]);
    let px0 = map.w as i64 + 80;

    // Long profile.
    let p = &sec.profile;
    let (s_lo, s_hi) = (p[0].s, p.last().unwrap().s.max(p[0].s + 1e-6));
    let mut lo = p.iter().map(|q| q.h).fold(f64::INFINITY, f64::min);
    let mut hi = p.iter().map(|q| q.h).fold(f64::NEG_INFINITY, f64::max);
    if let Some(sl) = f.sea_level {
        lo = lo.min(sl);
        hi = hi.max(sl);
    }
    let pad = ((hi - lo) * 0.08).max(0.5);
    let (lo, hi) = (lo - pad, hi + pad);
    let y_of = |h: f64, y0: i64, hh: i64, lo: f64, hi: f64| y0 as f64 + hh as f64 * (1.0 - (h - lo) / (hi - lo));
    let y0 = 30i64;
    let vex = (s_hi - s_lo) / pw as f64 / ((hi - lo) / ph as f64);
    plot_axes(&mut c, px0, y0, pw, ph, &format!("LONG PROFILE  VERT EXAG {vex:.1}X"), (s_lo, s_hi), (lo, hi), "M");
    if let Some(sl) = f.sea_level {
        let y = y_of(sl, y0, ph, lo, hi);
        c.line(px0 as f64, y, (px0 + pw) as f64, y, [60, 120, 220], 1);
    }
    for w in p.windows(2) {
        let xa = px0 as f64 + (w[0].s - s_lo) / (s_hi - s_lo) * pw as f64;
        let xb = px0 as f64 + (w[1].s - s_lo) / (s_hi - s_lo) * pw as f64;
        c.line(xa, y_of(w[0].h, y0, ph, lo, hi), xb, y_of(w[1].h, y0, ph, lo, hi), [30, 30, 30], 2);
    }
    for (k, cr) in sec.crosses.iter().enumerate() {
        let x = px0 as f64 + (cr.s - s_lo) / (s_hi - s_lo) * pw as f64;
        c.line(x, (y0 + ph - 6) as f64, x, (y0 + ph) as f64, col(k), 2);
    }

    // Cross-sections overlaid.
    if !sec.crosses.is_empty() {
        let y1 = y0 + ph + 60;
        let hw = sec.crosses.iter().flat_map(|c| c.samples.iter().map(|q| q.0.abs())).fold(1e-6, f64::max);
        let mut lo2 = f64::INFINITY;
        let mut hi2 = f64::NEG_INFINITY;
        for cr in &sec.crosses {
            for q in &cr.samples {
                lo2 = lo2.min(q.1);
                hi2 = hi2.max(q.1);
            }
        }
        let pad = ((hi2 - lo2) * 0.08).max(0.5);
        let (lo2, hi2) = (lo2 - pad, hi2 + pad);
        let vex2 = (2.0 * hw) / pw as f64 / ((hi2 - lo2) / ph as f64);
        let shapes: Vec<&str> = sec.crosses.iter().map(|c| c.shape).collect();
        let crowns = shapes.iter().filter(|s| **s == "crown").count();
        let swales = shapes.iter().filter(|s| **s == "swale").count();
        plot_axes(&mut c, px0, y1, pw, ph, &format!("CROSS SECTIONS {}  CROWN {crowns}  SWALE {swales}  VERT EXAG {vex2:.1}X", sec.crosses.len()), (-hw, hw), (lo2, hi2), "M");
        let mid = px0 as f64 + pw as f64 / 2.0;
        c.line(mid, y1 as f64, mid, (y1 + ph) as f64, [190, 190, 190], 1);
        for (k, cr) in sec.crosses.iter().enumerate() {
            for w in cr.samples.windows(2) {
                let xa = mid + w[0].0 / hw * pw as f64 / 2.0;
                let xb = mid + w[1].0 / hw * pw as f64 / 2.0;
                c.line(xa, y_of(w[0].1, y1, ph, lo2, hi2), xb, y_of(w[1].1, y1, ph, lo2, hi2), col(k), 1);
            }
        }
    }
    c
}
