//! Measures the dusk look of a landscape capture (a game frame or a photo) from the image alone:
//! (a) haze, how far ground color moves toward the horizon sky with distance, and (b) the light
//! split, how much warmer lit ground is than shadowed ground (Lab b*).
//!
//! Distance comes from the angle below the horizon: on flat ground the distance roughly halves
//! with each doubling of that angle, so the bands sit 1-2%, 2-4%, 4-8%, 8-16% and 16-32% of the
//! image height below the horizon. Mountains, water and tilted cameras break that assumption.
//!
//! There is no pass or fail. On 43 photos of open storm country the haze ratio ran from 0.23 to
//! 1.9 (median 0.79), because a bright band under a storm base changes the horizon sky color. Use
//! it to compare a capture with a reference image of the look you want.
use super::draw::Canvas;
use serde_json::{json, Value};

pub const BANDS: [(f64, f64); 5] = [(0.01, 0.02), (0.02, 0.04), (0.04, 0.08), (0.08, 0.16), (0.16, 0.32)];

#[derive(Clone, Debug)]
pub struct Opts {
    /// Horizon as a share of the image height from the top; `None` finds it.
    pub horizon: Option<f64>,
    /// Images wider than this are scaled down first.
    pub max_width: u32,
    /// Column width, in pixels, of the patches whose lightness spread gives a band's contrast.
    pub chunk: usize,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { horizon: None, max_width: 1600, chunk: 32 }
    }
}

#[derive(Clone, Debug)]
pub struct Band {
    pub lo: f64,
    pub hi: f64,
    pub rows: (usize, usize),
    /// Median lightness standard deviation over `chunk`-wide patches.
    pub contrast: f64,
    /// Lab distance from the band's median color to the horizon sky color.
    pub de_sky: f64,
    pub lab: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct Look {
    pub width: usize,
    pub height: usize,
    pub horizon: f64,
    pub horizon_auto: bool,
    pub sky_lab: [f64; 3],
    pub bands: Vec<Band>,
    /// Far band's `de_sky` over the nearest band's: low means distant ground fades into the sky.
    pub haze: Option<f64>,
    /// Far band's contrast over the nearest band's. Perspective packs more ground into each far
    /// pixel, so this rises on flat ground without haze; read it next to `haze`.
    pub haze_contrast: Option<f64>,
    /// Index of the band used as near ground for the two ratios.
    pub near_band: Option<usize>,
    pub lit_lab: Option<[f64; 3]>,
    pub shadow_lab: Option<[f64; 3]>,
    /// Lit ground b* minus shadowed ground b*: positive is warm light over cool shadow.
    pub split: Option<f64>,
    pub notes: Vec<String>,
}

fn lin(c: f64) -> f64 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// sRGB (0..255) to CIE Lab, D65.
pub fn lab(r: u8, g: u8, b: u8) -> [f64; 3] {
    let (r, g, b) = (lin(r as f64 / 255.0), lin(g as f64 / 255.0), lin(b as f64 / 255.0));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn dist(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { 0.5 * (v[n / 2 - 1] + v[n / 2]) }
}

fn median_lab(px: &[[f64; 3]]) -> [f64; 3] {
    let mut out = [0.0; 3];
    for (k, o) in out.iter_mut().enumerate() {
        let mut v: Vec<f64> = px.iter().map(|p| p[k]).collect();
        *o = median(&mut v);
    }
    out
}

fn mean_lab(px: &[[f64; 3]]) -> [f64; 3] {
    let n = px.len().max(1) as f64;
    let mut out = [0.0; 3];
    for p in px {
        for k in 0..3 {
            out[k] += p[k] / n;
        }
    }
    out
}

/// Row where detail rises and lightness falls the most going down (sky above, ground below),
/// searched between 15% and 85% of the height.
pub fn find_horizon(l: &[f64], w: usize, h: usize) -> usize {
    let tex: Vec<f64> = (0..h).map(|y| (1..w).map(|x| (l[y * w + x] - l[y * w + x - 1]).abs()).sum::<f64>() / (w - 1).max(1) as f64).collect();
    let row: Vec<f64> = (0..h).map(|y| l[y * w..(y + 1) * w].iter().sum::<f64>() / w as f64).collect();
    let win = (h / 10).max(1);
    let mean = |v: &[f64], a: usize, b: usize| v[a..b].iter().sum::<f64>() / (b - a).max(1) as f64;
    let (mut best, mut by) = (f64::NEG_INFINITY, h / 2);
    for y in (h * 15 / 100).max(1)..(h * 85 / 100).max(2) {
        let (a, b) = (y.saturating_sub(win), (y + win).min(h));
        let s = (mean(&tex, y, b) - mean(&tex, a, y)) + 0.5 * (mean(&row, a, y) - mean(&row, y, b));
        if s > best {
            best = s;
            by = y;
        }
    }
    by
}

pub fn analyze(img: &image::RgbImage, o: &Opts) -> Result<Look, String> {
    let img = if img.width() > o.max_width {
        let h = (img.height() as f64 * o.max_width as f64 / img.width() as f64).round().max(1.0) as u32;
        image::imageops::resize(img, o.max_width, h, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < 64 || h < 64 {
        return Err(format!("image is {w} x {h}; need at least 64 x 64"));
    }
    let px: Vec<[f64; 3]> = img.pixels().map(|p| lab(p[0], p[1], p[2])).collect();
    let l: Vec<f64> = px.iter().map(|p| p[0]).collect();
    let (y0, auto) = match o.horizon {
        Some(f) if (0.0..1.0).contains(&f) => ((f * h as f64).round() as usize, false),
        Some(f) => return Err(format!("--horizon {f}: give a share of the height between 0 and 1")),
        None => (find_horizon(&l, w, h), true),
    };
    let rows = |a: usize, b: usize| px[a * w..b * w].to_vec();
    let mut notes = Vec::new();
    let (sa, sb) = (y0.saturating_sub((0.06 * h as f64).round() as usize), y0.saturating_sub((0.01 * h as f64).round() as usize).max(1));
    if sb <= sa {
        return Err("no sky above the horizon to sample; set --horizon".into());
    }
    let sky = median_lab(&rows(sa, sb));
    let mut bands = Vec::new();
    for &(lo, hi) in BANDS.iter() {
        // At least one row per band, so small images (a 172-row panel) keep their near bands.
        let a = y0 + ((lo * h as f64).round() as usize).max(1);
        let b = (y0 + (hi * h as f64).round() as usize).max(a + 1);
        if b > h {
            break;
        }
        let blk = rows(a, b);
        let mut cs = Vec::new();
        let mut x = 0;
        while x + o.chunk <= w {
            let v: Vec<f64> = (a..b).flat_map(|y| (x..x + o.chunk).map(move |xx| (y, xx))).map(|(y, xx)| l[y * w + xx]).collect();
            let m = v.iter().sum::<f64>() / v.len() as f64;
            cs.push((v.iter().map(|t| (t - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt());
            x += o.chunk;
        }
        let c = median_lab(&blk);
        bands.push(Band { lo, hi, rows: (a, b), contrast: median(&mut cs), de_sky: dist(&c, &sky), lab: c });
    }
    let (mut haze, mut haze_contrast, mut near_band) = (None, None, None);
    if bands.len() >= 4 {
        let (far, ni) = (&bands[0], bands.len() - 1);
        let near = &bands[ni];
        haze = Some(far.de_sky / near.de_sky.max(1e-6));
        haze_contrast = Some(far.contrast / near.contrast.max(1e-6));
        near_band = Some(ni);
        if near.de_sky < 3.0 {
            notes.push("near ground is within 3 dE of the horizon sky; the haze ratio is unreliable".into());
        }
    } else {
        notes.push(format!("only {} ground bands fit below the horizon (need 4, to 16% of the height); no haze ratios", bands.len()));
    }
    let g0 = (y0 + (0.02 * h as f64).round() as usize).min(h);
    let mut ground: Vec<[f64; 3]> = rows(g0, h).into_iter().filter(|p| p[0] > 4.0).collect();
    let (mut lit_lab, mut shadow_lab, mut split) = (None, None, None);
    if ground.len() >= 200 {
        ground.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let n = ground.len();
        let sh = mean_lab(&ground[..(n * 3 / 10).max(1)]);
        let lt = mean_lab(&ground[n * 9 / 10..]);
        split = Some(lt[2] - sh[2]);
        lit_lab = Some(lt);
        shadow_lab = Some(sh);
    } else {
        notes.push("too little ground below the horizon for the light split".into());
    }
    Ok(Look { width: w, height: h, horizon: y0 as f64 / h as f64, horizon_auto: auto, sky_lab: sky, bands, haze, haze_contrast, near_band, lit_lab, shadow_lab, split, notes })
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn lab_json(v: &[f64; 3]) -> Value {
    json!([r2(v[0]), r2(v[1]), r2(v[2])])
}

pub fn report_json(k: &Look) -> Value {
    json!({
        "size": [k.width, k.height],
        "horizon": r2(k.horizon * 1000.0) / 1000.0,
        "horizon_auto": k.horizon_auto,
        "sky_lab": lab_json(&k.sky_lab),
        "bands": k.bands.iter().map(|b| json!({
            "below_horizon": [b.lo, b.hi], "rows": [b.rows.0, b.rows.1],
            "contrast": r2(b.contrast), "de_sky": r2(b.de_sky), "lab": lab_json(&b.lab),
        })).collect::<Vec<_>>(),
        "haze": k.haze.map(r2),
        "haze_contrast": k.haze_contrast.map(r2),
        "near_band": k.near_band,
        "lit_lab": k.lit_lab.as_ref().map(lab_json),
        "shadow_lab": k.shadow_lab.as_ref().map(lab_json),
        "split": k.split.map(r2),
        "notes": k.notes,
    })
}

/// The analyzed image with the horizon (red), the sky sample (cyan) and band edges (green).
pub fn overlay(img: &image::RgbImage, k: &Look) -> Canvas {
    let img = if img.width() as usize != k.width {
        image::imageops::resize(img, k.width as u32, k.height as u32, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let mut c = Canvas::new(k.width, k.height, [0, 0, 0]);
    for (x, y, p) in img.enumerate_pixels() {
        c.put(x as i64, y as i64, [p[0], p[1], p[2]]);
    }
    let w = k.width as f64;
    let y0 = (k.horizon * k.height as f64).round();
    let s = |f: f64| (f * k.height as f64).round();
    c.fill(0, (y0 - s(0.06)) as i64, 14, (y0 - s(0.01)) as i64, [0, 220, 230], 0.8);
    for b in &k.bands {
        for y in [b.rows.0, b.rows.1] {
            c.line(0.0, y as f64, w * 0.08, y as f64, [40, 230, 60], 2);
        }
    }
    c.line(0.0, y0, w, y0, [235, 30, 30], 2);
    c
}
