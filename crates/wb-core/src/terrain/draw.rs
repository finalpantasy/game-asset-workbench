//! Drawing for terrain reviews: hillshade, contour lines, overlays, and a small RGBA canvas with
//! lines, boxes and text. No file IO here; the command writes the PNGs.
use super::field::{quantile, Field};

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

impl Canvas {
    pub fn new(w: usize, h: usize, bg: [u8; 3]) -> Canvas {
        let mut rgba = vec![255u8; w * h * 4];
        for p in rgba.chunks_exact_mut(4) {
            p[..3].copy_from_slice(&bg);
        }
        Canvas { w, h, rgba }
    }

    pub fn blend(&mut self, x: i64, y: i64, c: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let i = (y as usize * self.w + x as usize) * 4;
        for t in 0..3 {
            self.rgba[i + t] = (self.rgba[i + t] as f32 * (1.0 - a) + c[t] as f32 * a).round() as u8;
        }
    }

    pub fn put(&mut self, x: i64, y: i64, c: [u8; 3]) {
        self.blend(x, y, c, 1.0);
    }

    /// A line `thick` pixels wide (square pen).
    pub fn line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3], thick: i64) {
        let n = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as usize).max(1);
        let r0 = -(thick - 1) / 2;
        for s in 0..=n {
            let t = s as f64 / n as f64;
            let (x, y) = ((x0 + (x1 - x0) * t).round() as i64, (y0 + (y1 - y0) * t).round() as i64);
            for dy in r0..r0 + thick {
                for dx in r0..r0 + thick {
                    self.put(x + dx, y + dy, c);
                }
            }
        }
    }

    pub fn rect(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, c: [u8; 3], thick: i64) {
        for t in 0..thick {
            for x in x0..=x1 {
                self.put(x, y0 + t, c);
                self.put(x, y1 - t, c);
            }
            for y in y0..=y1 {
                self.put(x0 + t, y, c);
                self.put(x1 - t, y, c);
            }
        }
    }

    pub fn fill(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, c: [u8; 3], a: f32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.blend(x, y, c, a);
            }
        }
    }

    pub fn dot(&mut self, x: f64, y: f64, r: f64, c: [u8; 3]) {
        let ri = r.ceil() as i64;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                if ((dx * dx + dy * dy) as f64) <= r * r {
                    self.put(x.round() as i64 + dx, y.round() as i64 + dy, c);
                }
            }
        }
    }

    pub fn text(&mut self, x: i64, y: i64, s: &str, scale: usize, c: [u8; 3]) {
        crate::font::draw(&mut self.rgba, self.w, self.h, x, y, s, scale, c);
    }

    pub fn blit(&mut self, src: &Canvas, x0: usize, y0: usize) {
        for y in 0..src.h {
            if y0 + y >= self.h {
                break;
            }
            for x in 0..src.w {
                if x0 + x >= self.w {
                    break;
                }
                let s = (y * src.w + x) * 4;
                let d = ((y0 + y) * self.w + x0 + x) * 4;
                self.rgba[d..d + 4].copy_from_slice(&src.rgba[s..s + 4]);
            }
        }
    }
}

/// Lambert hillshade, 0 (dark) to 1, sun from `azimuth_deg` (0 = -z, clockwise toward +x) at
/// `altitude_deg`, heights exaggerated by `zfactor`.
pub fn hillshade(f: &Field, azimuth_deg: f64, altitude_deg: f64, zfactor: f64) -> Vec<f32> {
    let az = azimuth_deg.to_radians();
    let alt = altitude_deg.to_radians();
    let (lx, lz, ly) = (az.sin() * alt.cos(), -az.cos() * alt.cos(), alt.sin());
    let mut out = vec![0f32; f.h.len()];
    for j in 0..f.nz {
        for i in 0..f.nx {
            let (gx, gz) = f.gradient(i, j);
            let (nx, ny, nz) = (-gx * zfactor, 1.0, -gz * zfactor);
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            out[j * f.nx + i] = (((nx * lx + ny * ly + nz * lz) / len).max(0.0)) as f32;
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum OverlayMode {
    /// 0 to 1 values tint orange (a mask).
    Tint,
    /// Values from the 2nd to the 98th percentile on a blue-yellow-red ramp.
    Heat,
    /// log(1 + v), then like Heat (flow accumulation).
    Log,
    /// Signed values: red below 0, blue above, scaled by the 98th percentile of |v|.
    Diverging,
}

impl OverlayMode {
    pub fn parse(s: &str) -> Result<OverlayMode, String> {
        Ok(match s {
            "tint" | "mask" => OverlayMode::Tint,
            "heat" => OverlayMode::Heat,
            "log" => OverlayMode::Log,
            "diverging" | "change" => OverlayMode::Diverging,
            _ => return Err(format!("overlay mode `{s}`: use tint, heat, log or diverging")),
        })
    }
}

pub struct ShadeOpts<'a> {
    pub scale: usize,
    pub contour: f64,
    pub major_every: usize,
    pub azimuth: f64,
    pub altitude: f64,
    pub zfactor: f64,
    pub overlay: Option<(&'a [f32], OverlayMode)>,
}

impl Default for ShadeOpts<'_> {
    fn default() -> Self {
        ShadeOpts { scale: 1, contour: 5.0, major_every: 5, azimuth: 315.0, altitude: 45.0, zfactor: 1.0, overlay: None }
    }
}

fn ramp(t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let stops: [(f32, [f32; 3]); 5] = [(0.0, [40.0, 60.0, 200.0]), (0.3, [40.0, 190.0, 230.0]), (0.55, [250.0, 240.0, 60.0]), (0.8, [250.0, 130.0, 30.0]), (1.0, [210.0, 20.0, 20.0])];
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let u = (t - w[0].0) / (w[1].0 - w[0].0);
            let mut c = [0u8; 3];
            for k in 0..3 {
                c[k] = (w[0].1[k] + (w[1].1[k] - w[0].1[k]) * u) as u8;
            }
            return c;
        }
    }
    [210, 20, 20]
}

/// Hillshade with a light land/water tint, contour lines and an optional overlay, `scale` pixels
/// per cell. North-up: x grows to the right and z grows upward (row j of the field is image row
/// nz - 1 - j).
pub fn shade(f: &Field, o: &ShadeOpts) -> Canvas {
    let s = o.scale.max(1);
    let hs = hillshade(f, o.azimuth, o.altitude, o.zfactor);
    let (w, h) = (f.nx * s, f.nz * s);
    let mut c = Canvas::new(w, h, [0, 0, 0]);
    let sea = f.sea_level;
    let (lo, hi) = f.min_max();
    // Overlay normalisation.
    let ov = o.overlay.map(|(v, mode)| {
        let vals: Vec<f32> = match mode {
            OverlayMode::Log => v.iter().map(|x| x.max(0.0).ln_1p()).collect(),
            _ => v.to_vec(),
        };
        let (a, b) = match mode {
            OverlayMode::Tint => (0.0, 1.0),
            OverlayMode::Diverging => {
                let abs: Vec<f32> = vals.iter().map(|x| x.abs()).filter(|&x| x > 0.0).collect();
                (0.0, quantile(&abs, 0.98).max(1e-9))
            }
            _ => (quantile(&vals, 0.02), quantile(&vals, 0.98)),
        };
        (vals, mode, a, b)
    });
    for j in 0..f.nz {
        for i in 0..f.nx {
            let k = j * f.nx + i;
            let hv = f.h[k] as f64;
            let l = 0.25 + 0.75 * hs[k];
            let base: [f32; 3] = match sea {
                Some(sl) if hv <= sl => {
                    let depth = ((sl - hv) / 30.0).clamp(0.0, 1.0) as f32;
                    [70.0 - 40.0 * depth, 140.0 - 60.0 * depth, 200.0 - 50.0 * depth]
                }
                _ => {
                    let t = if hi > lo { ((hv - sea.unwrap_or(lo as f64)) / (hi as f64 - sea.unwrap_or(lo as f64)).max(1e-6)).clamp(0.0, 1.0) as f32 } else { 0.5 };
                    [200.0 + 30.0 * t, 205.0 + 10.0 * t, 170.0 + 40.0 * t]
                }
            };
            let mut px = [(base[0] * l) as u8, (base[1] * l) as u8, (base[2] * l) as u8];
            if let Some((vals, mode, a, b)) = &ov {
                let v = vals[k];
                let (col, alpha) = match mode {
                    OverlayMode::Tint => ([255u8, 120, 0], 0.55 * v.clamp(0.0, 1.0)),
                    OverlayMode::Diverging => {
                        let t = (v / *b).clamp(-1.0, 1.0);
                        if t < 0.0 {
                            ([220, 30, 30], 0.85 * -t)
                        } else {
                            ([30, 80, 230], 0.85 * t)
                        }
                    }
                    _ => {
                        let t = if b > a { (v - *a) / (*b - *a) } else { 0.0 };
                        (ramp(t), 0.25 + 0.5 * t.clamp(0.0, 1.0))
                    }
                };
                for t in 0..3 {
                    px[t] = (px[t] as f32 * (1.0 - alpha) + col[t] as f32 * alpha) as u8;
                }
            }
            for dy in 0..s {
                for dx in 0..s {
                    let p = ((j * s + dy) * w + i * s + dx) * 4;
                    c.rgba[p..p + 3].copy_from_slice(&px);
                }
            }
        }
    }
    // Contours: a pixel is on a line where the band index changes toward its right or lower neighbour.
    if o.contour > 0.0 {
        let band = |v: f32| (v as f64 / o.contour).floor() as i64;
        for j in 0..f.nz {
            for i in 0..f.nx {
                let b0 = band(f.at(i, j));
                for (ii, jj) in [(i + 1, j), (i, j + 1)] {
                    if ii >= f.nx || jj >= f.nz {
                        continue;
                    }
                    let b1 = band(f.at(ii, jj));
                    if b0 == b1 {
                        continue;
                    }
                    let crossed = b0.max(b1);
                    let major = o.major_every > 0 && crossed.rem_euclid(o.major_every as i64) == 0;
                    let is_sea = sea.is_some_and(|sl| (crossed as f64 * o.contour - sl).abs() < 1e-6);
                    let (col, a) = if is_sea { ([20, 40, 120], 1.0) } else if major { ([60, 40, 20], 0.85) } else { ([90, 70, 40], 0.45) };
                    for dy in 0..s {
                        for dx in 0..s {
                            c.blend((i * s + dx) as i64, (j * s + dy) as i64, col, a);
                        }
                    }
                }
            }
        }
    }
    // Coastline in dark blue whatever the contour interval.
    if let Some(sl) = sea {
        let sl = sl as f32;
        for j in 0..f.nz {
            for i in 0..f.nx {
                let a = f.at(i, j) > sl;
                let edge = (i + 1 < f.nx && (f.at(i + 1, j) > sl) != a) || (j + 1 < f.nz && (f.at(i, j + 1) > sl) != a);
                if edge {
                    for dy in 0..s {
                        for dx in 0..s {
                            c.put((i * s + dx) as i64, (j * s + dy) as i64, [20, 40, 120]);
                        }
                    }
                }
            }
        }
    }
    // Rows were drawn top-down in z; flip so larger z (north) is at the top.
    let row = w * 4;
    for y in 0..h / 2 {
        let (top, bot) = c.rgba.split_at_mut((h - 1 - y) * row);
        top[y * row..(y + 1) * row].swap_with_slice(&mut bot[..row]);
    }
    c
}

/// Scale (pixels per cell) so the longer side is at least `min_px` and at most 4 per cell.
pub fn auto_scale(f: &Field, min_px: usize) -> usize {
    let long = f.nx.max(f.nz).max(1);
    min_px.div_ceil(long).clamp(1, 4)
}

/// Pixel center of grid point (gx, gz) in a north-up picture drawn at `s` pixels per cell.
pub fn px(f: &Field, gx: f64, gz: f64, s: f64) -> (f64, f64) {
    (gx * s + s / 2.0, ((f.nz - 1) as f64 - gz) * s + s / 2.0)
}

/// Pixel box (x0, y0, x1, y1, inclusive) of the grid square from (gx0, gz0) with side `side` cells.
pub fn box_px(f: &Field, gx0: f64, gz0: f64, side: f64, s: f64) -> (i64, i64, i64, i64) {
    let x0 = (gx0 * s) as i64;
    let x1 = ((gx0 + side) * s) as i64 - 1;
    let y0 = ((f.nz as f64 - gz0 - side) * s) as i64;
    let y1 = ((f.nz as f64 - gz0) * s) as i64 - 1;
    (x0, y0, x1, y1)
}

/// A north arrow (top right) and a scale bar with a round length (bottom left), for a north-up
/// picture of `f` at `s` pixels per cell.
pub fn decorate(c: &mut Canvas, f: &Field, s: f64) {
    let (w, h) = (c.w as f64, c.h as f64);
    // North arrow.
    let (ax, ay) = (w - 24.0, 14.0);
    c.fill(ax as i64 - 14, ay as i64 - 6, ax as i64 + 14, ay as i64 + 46, [255, 255, 255], 0.75);
    c.line(ax, ay + 40.0, ax, ay + 6.0, [20, 20, 20], 3);
    for k in 0..10 {
        let k = k as f64;
        c.line(ax - k * 0.8, ay + 6.0 + k, ax + k * 0.8, ay + 6.0 + k, [20, 20, 20], 1);
    }
    c.text(ax as i64 - 2, ay as i64 + 24, "N", 1, [20, 20, 20]);
    // Scale bar: the largest 1, 2, 5 x 10^k meters that fits in a quarter of the width.
    let m_per_px = f.cell / s.max(1e-9);
    let target = 0.25 * w * m_per_px;
    let mag = 10f64.powf(target.log10().floor());
    let len_m = [5.0, 2.0, 1.0].iter().map(|k| k * mag).find(|&v| v <= target).unwrap_or(mag);
    let len_px = len_m / m_per_px;
    let (x0, y0) = (12.0, h - 18.0);
    c.fill(x0 as i64 - 6, y0 as i64 - 20, (x0 + len_px) as i64 + 6, y0 as i64 + 8, [255, 255, 255], 0.75);
    c.fill(x0 as i64, y0 as i64, (x0 + len_px / 2.0) as i64, y0 as i64 + 4, [20, 20, 20], 1.0);
    c.rect(x0 as i64, y0 as i64, (x0 + len_px) as i64, y0 as i64 + 4, [20, 20, 20], 1);
    let label = if len_m >= 1000.0 { format!("{} KM", len_m / 1000.0) } else { format!("{len_m} M") };
    c.text(x0 as i64, y0 as i64 - 14, &label, 1, [20, 20, 20]);
}
