use super::artifacts::{self, Opts as AOpts};
use super::erode::{erode, flow_accumulation, Params};
use super::field::Field;
use super::section::{self, Opts as SOpts};
use super::synth;

fn bytes(f: &Field) -> Vec<u8> {
    f.h.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn small_params(droplets: usize, seed: u64) -> Params {
    Params { droplets, seed, ..Default::default() }
}

fn eroded_island(n: usize) -> Field {
    let f = synth::make("island", n, n, 4.0, 7).unwrap();
    erode(&f, None, &small_params(n * n, 3)).unwrap().field
}

#[test]
fn erosion_is_deterministic_for_a_seed() {
    let f = synth::make("island", 96, 96, 4.0, 11).unwrap();
    let a = erode(&f, None, &small_params(8000, 5)).unwrap();
    let b = erode(&f, None, &small_params(8000, 5)).unwrap();
    let c = erode(&f, None, &small_params(8000, 6)).unwrap();
    assert_eq!(bytes(&a.field), bytes(&b.field), "same seed must give the same bytes");
    assert_ne!(bytes(&a.field), bytes(&f), "erosion changed nothing");
    assert_ne!(bytes(&a.field), bytes(&c.field), "a different seed should differ");
}

#[test]
fn mask_zero_cells_never_change() {
    let f = synth::make("island", 96, 96, 4.0, 2).unwrap();
    let mut mask = vec![1f32; 96 * 96];
    for j in 0..96 {
        for i in 0..96 {
            if i < 48 || (40..50).contains(&j) {
                mask[j * 96 + i] = 0.0;
            } else if i < 60 {
                mask[j * 96 + i] = 0.5;
            }
        }
    }
    let out = erode(&f, Some(&mask), &small_params(20000, 9)).unwrap().field;
    let mut changed_open = 0;
    for k in 0..96 * 96 {
        if mask[k] == 0.0 {
            assert_eq!(out.h[k].to_bits(), f.h[k].to_bits(), "masked cell {k} changed");
        } else if out.h[k] != f.h[k] {
            changed_open += 1;
        }
    }
    assert!(changed_open > 500, "only {changed_open} open cells changed");
}

/// Standard deviation of height around a ring (angular roughness): channels make it grow.
fn ring_sd(f: &Field, r: f64) -> f64 {
    let (cx, cz) = ((f.nx - 1) as f64 / 2.0, (f.nz - 1) as f64 / 2.0);
    let v: Vec<f64> = (0..720).map(|k| k as f64 / 720.0 * std::f64::consts::TAU).map(|a| f.sample_grid(cx + r * a.cos(), cz + r * a.sin())).collect();
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

fn ring_mean(f: &Field, vals: &[f32], r0: f64, r1: f64) -> f64 {
    let (cx, cz) = ((f.nx - 1) as f64 / 2.0, (f.nz - 1) as f64 / 2.0);
    let (mut s, mut n) = (0.0, 0);
    for j in 0..f.nz {
        for i in 0..f.nx {
            let r = (i as f64 - cx).hypot(j as f64 - cz);
            if r >= r0 && r < r1 {
                s += vals[j * f.nx + i] as f64;
                n += 1;
            }
        }
    }
    s / n as f64
}

#[test]
fn erosion_carves_drainage_on_a_cone() {
    let f = synth::make("cone", 128, 128, 4.0, 4).unwrap();
    let out = erode(&f, None, &small_params(40000, 1)).unwrap().field;
    let (before, after) = (ring_sd(&f, 35.0), ring_sd(&out, 35.0));
    assert!(after > 3.0 * before && after > 0.15, "no channels: ring roughness {before:.3} -> {after:.3}");
    let acc = flow_accumulation(&out);
    let inner = ring_mean(&out, &acc, 8.0, 14.0);
    let outer = ring_mean(&out, &acc, 44.0, 50.0);
    // Mean accumulation equals mean upslope area, which grows downhill.
    assert!(outer > 2.0 * inner, "flow accumulation does not grow downhill: inner {inner:.1}, outer {outer:.1}");
    // Drainage concentrates: the strongest channel on the outer ring carries far more than the mean.
    let max_outer = (0..f.nx * f.nz)
        .filter(|&k| {
            let (i, j) = ((k % f.nx) as f64 - 63.5, (k / f.nx) as f64 - 63.5);
            (44.0..50.0).contains(&i.hypot(j))
        })
        .map(|k| acc[k])
        .fold(0.0f32, f32::max) as f64;
    assert!(max_outer > 5.0 * outer, "no concentrated channel: max {max_outer:.1}, mean {outer:.1}");
}

#[test]
fn artifacts_fail_a_sine_bump_grid() {
    let f = synth::make("bumps", 160, 160, 4.0, 1).unwrap();
    let r = artifacts::analyze(&f, &AOpts::default()).unwrap();
    assert!(!r.periodic_pass, "periodic check missed the bump grid (max {:.2})", r.periodic_max);
    let top = &r.periodic[0];
    assert!((top.wavelength_m - 48.0).abs() < 8.0 || (top.wavelength_m - 48.0 * 0.7071).abs() < 8.0, "wavelength {:.1} m, the grid repeats every 48 m", top.wavelength_m);
    assert!(!r.pass());
}

#[test]
fn artifacts_fail_a_straight_trench() {
    let plain = synth::make("noise", 192, 192, 4.0, 21).unwrap();
    let rp = artifacts::analyze(&plain, &AOpts::default()).unwrap();
    assert!(rp.lines_pass, "control noise field already has straight lines: {:?}", rp.lines.first());
    let f = synth::make("trench", 192, 192, 4.0, 21).unwrap();
    let r = artifacts::analyze(&f, &AOpts::default()).unwrap();
    assert!(!r.lines_pass, "straight trench not found");
    let l = r.lines.iter().find(|l| l.kind == "gully").expect("the trench floor is a gully");
    // The trench runs 70% of the width across at atan(0.45 / 0.70) = 32.7 degrees.
    assert!((l.angle_deg - 32.7).abs() < 4.0, "trench angle {:.1}", l.angle_deg);
    assert!(l.length_m > 300.0, "trench run only {:.0} m", l.length_m);
    assert!(!r.pass());
}

#[test]
fn artifacts_fail_a_constant_width_beach_ring() {
    let f = synth::make("ring", 192, 192, 4.0, 1).unwrap();
    let r = artifacts::analyze(&f, &AOpts::default()).unwrap();
    let c = r.coast.as_ref().expect("ring has a sea level");
    assert!(!c.segments.is_empty());
    assert!(!c.pass, "constant-width beach passed: median beach CV {:?}", c.median_beach_cv);
    assert!(!r.pass());
}

#[test]
fn artifacts_pass_an_eroded_multiscale_island() {
    let f = eroded_island(192);
    let r = artifacts::analyze(&f, &AOpts::default()).unwrap();
    let c = r.coast.as_ref().unwrap();
    assert!(r.periodic_pass, "periodic: max {:.2}, {:?}", r.periodic_max, r.periodic.first());
    assert!(r.lines_pass, "lines: {:?}", r.lines.first());
    assert!(c.pass, "coast: beach even share {:.2}, shallow even share {:.2}", c.share_even_beach, c.share_even_shallow);
    assert!(c.segments.len() >= 4, "too few coast segments checked: {}", c.segments.len());
    let s = &r.scale;
    assert!(s.skipped.is_none() && s.pass(), "scale: peak {:.2}x at {:.0} m, slope {:.2}", s.peak_ratio, s.peak_wavelength_m, s.slope);
}

#[test]
fn scale_check_fails_single_octave_ridged_noise() {
    for seed in [1, 2, 3] {
        let f = synth::make("ridged", 256, 256, 30.0, seed).unwrap();
        let r = artifacts::analyze(&f, &AOpts::default()).unwrap();
        let s = &r.scale;
        assert!(!s.pass(), "seed {seed}: ridged noise passed: peak {:.2}x, slope {:.2}", s.peak_ratio, s.slope);
        assert!(!r.pass());
    }
}

#[test]
fn scale_check_passes_multiscale_noise() {
    for seed in [1, 2, 3] {
        let f = synth::make("noise", 256, 256, 30.0, seed).unwrap();
        let s = artifacts::analyze(&f, &AOpts::default()).unwrap().scale;
        assert!(s.pass(), "seed {seed}: peak {:.2}x at {:.0} m, slope {:.2}", s.peak_ratio, s.peak_wavelength_m, s.slope);
        // synth noise is a power law with slope 3.6.
        assert!((s.slope - 3.6).abs() < 0.4, "seed {seed}: measured slope {:.2}, made with 3.6", s.slope);
        assert!(s.peak_ratio < 1.4, "seed {seed}: a pure power law has no peak, got {:.2}x", s.peak_ratio);
    }
}

#[test]
fn scale_check_reports_the_band_of_a_single_scale() {
    let f = synth::make("ridged", 256, 256, 10.0, 4).unwrap();
    let s = artifacts::analyze(&f, &AOpts::default()).unwrap().scale;
    // Ridged noise folds its 16-cell band, so the peak sits at 16 cells or half of it (one harmonic).
    let wl = s.peak_wavelength_m;
    assert!((60.0..=230.0).contains(&wl), "peak at {wl:.0} m; the noise was made at 160 m");
}

#[test]
fn scale_check_skips_small_or_flat_fields() {
    let small = synth::make("noise", 48, 48, 4.0, 1).unwrap();
    assert!(artifacts::analyze(&small, &AOpts::default()).unwrap().scale.skipped.is_some());
    let mut flat = synth::make("noise", 128, 128, 4.0, 1).unwrap();
    flat.h.iter_mut().enumerate().for_each(|(k, v)| *v = 12.0 + 0.002 * (k % 128) as f32 + 0.01 * *v / 20.0);
    let s = artifacts::analyze(&flat, &AOpts::default()).unwrap().scale;
    assert!(s.skipped.is_some(), "near-flat tilted field was judged: rms {:.3}", s.relief_rms_m);
}

#[test]
fn section_across_a_ridge_reports_its_crown() {
    let mut f = Field::new(100, 80, 2.0);
    f.origin_x = 1000.0;
    f.origin_z = -50.0;
    for j in 0..80 {
        for i in 0..100 {
            let x = 1000.0 + i as f64 * 2.0;
            f.h[j * 100 + i] = (10.0 + 20.0 * (-((x - 1100.0) / 15.0).powi(2)).exp()) as f32;
        }
    }
    let line = section::parse_line("1020,30;1180,30").unwrap();
    let sec = section::section(&f, &line, &SOpts { cross_step_m: 40.0, half_width_m: 20.0, ..Default::default() }).unwrap();
    let j = section::report_json(&f, &sec, &SOpts::default());
    let crown = &j["profile_summary"]["crown"];
    assert!((crown["h"].as_f64().unwrap() - 30.0).abs() < 0.05, "crown {crown}");
    assert!((crown["x"].as_f64().unwrap() - 1100.0).abs() < 1.5, "crown at {crown}");
    // A cross-section along the ridge line (perpendicular to the walk) at the crest is flat on top;
    // the walk itself crosses the ridge, so a section line along the crest sees a crown across x.
    let along = section::section(&f, &section::parse_line("1100,-40;1100,100").unwrap(), &SOpts { cross_step_m: 50.0, half_width_m: 30.0, ..Default::default() }).unwrap();
    assert!(along.crosses.iter().all(|c| c.shape == "crown"), "{:?}", along.crosses.iter().map(|c| c.shape).collect::<Vec<_>>());
    assert!(along.crosses.iter().all(|c| (c.max_h - 30.0).abs() < 0.05 && c.max_offset.abs() < 1.5));
}

#[test]
fn files_round_trip() {
    let mut f = synth::make("island", 40, 30, 3.0, 5).unwrap();
    f.origin_x = -12.5;
    let dir = std::env::temp_dir().join(format!("gaw-terrain-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    f.save(&dir.join("t")).unwrap();
    let g = Field::load(&dir.join("t.hf.json")).unwrap();
    assert_eq!(f, g);
    let (lo, hi) = f.min_max();
    f.save_png16(&dir.join("t.png"), lo as f64, hi as f64).unwrap();
    let p = Field::load_png(&dir.join("t.png"), lo as f64, hi as f64, 3.0).unwrap();
    let step = (hi - lo) as f64 / 65535.0;
    assert!(f.h.iter().zip(&p.h).all(|(a, b)| ((a - b) as f64).abs() <= step), "png16 round trip off by more than one step");
    std::fs::remove_dir_all(&dir).ok();
}


/// Land pixels (red over blue) in the top and bottom halves of a picture.
fn land_halves(c: &super::draw::Canvas) -> (usize, usize) {
    let (mut top, mut bottom) = (0, 0);
    for y in 0..c.h {
        for x in 0..c.w {
            let p = &c.rgba[(y * c.w + x) * 4..];
            if p[0] as i32 > p[2] as i32 + 20 {
                if y < c.h / 2 {
                    top += 1;
                } else {
                    bottom += 1;
                }
            }
        }
    }
    (top, bottom)
}

#[test]
fn pictures_are_north_up() {
    // Sea everywhere except a peak near the high-z (north) edge.
    let mut f = Field::new(64, 80, 4.0);
    f.sea_level = Some(0.0);
    for j in 0..80 {
        for i in 0..64 {
            let d = (i as f64 - 32.0).hypot(j as f64 - 66.0);
            f.h[j * 64 + i] = (30.0 - 2.0 * d) as f32;
        }
    }
    let c = super::draw::shade(&f, &super::draw::ShadeOpts { scale: 2, contour: 0.0, ..Default::default() });
    let (top, bottom) = land_halves(&c);
    assert!(top > 100 && bottom == 0, "the peak at high z must draw in the upper half: top {top}, bottom {bottom}");
    // Overlay markers use the same mapping: the high-z grid point lands near the top.
    let (x, y) = super::draw::px(&f, 32.0, 66.0, 2.0);
    assert!(y < c.h as f64 / 2.0 && (x - 65.0).abs() < 1.0, "px maps the peak to ({x}, {y})");
    let r = artifacts::analyze(&f, &AOpts::default()).unwrap();
    let (top, bottom) = land_halves(&artifacts::overlay(&f, &r, 2));
    assert!(top > bottom, "artifacts overlay is not north-up: top {top}, bottom {bottom}");
}

/// A level-camera landscape: sky gradient above row `hz`, textured ground below. Ground at angle
/// `t` below the horizon (share of the height) sits at distance ~1/t; `fog` is the share of sky
/// color mixed in per unit of 1/(100 t), capped at 1. `lit` and `shadow` are the ground colors.
fn scene(w: u32, h: u32, hz: u32, fog: f64, lit: [f64; 3], shadow: [f64; 3], seed: u64) -> image::RgbImage {
    let mut rng = super::field::Rng::new(seed);
    let sky = [196.0, 170.0, 190.0];
    image::RgbImage::from_fn(w, h, |x, y| {
        let v = if y < hz {
            let t = y as f64 / hz as f64;
            [120.0 + 76.0 * t, 110.0 + 60.0 * t, 170.0 + 20.0 * t]
        } else {
            let t = ((y - hz) as f64 + 0.5) / h as f64;
            // Patchy fields: lit or shadowed blocks whose size shrinks toward the horizon.
            let cell = (400.0 * t).max(1.0);
            let k = ((x as f64 / cell).floor() as i64).wrapping_mul(73_856_093) ^ ((y as f64 / cell).floor() as i64).wrapping_mul(19_349_663);
            let lit_patch = (k.rem_euclid(97)) < 55;
            let base = if lit_patch { lit } else { shadow };
            let n = 1.0 + 0.08 * rng.normal();
            let mix = (fog / (100.0 * t)).min(1.0);
            [0, 1, 2].map(|c| base[c] * n * (1.0 - mix) + sky[c] * mix)
        };
        image::Rgb(v.map(|c| c.clamp(0.0, 255.0) as u8))
    })
}

#[test]
fn look_finds_the_horizon_of_a_level_scene() {
    let img = scene(800, 450, 270, 0.0, [150.0, 120.0, 70.0], [60.0, 70.0, 95.0], 1);
    let k = super::look::analyze(&img, &Default::default()).unwrap();
    assert!((k.horizon - 0.6).abs() < 0.02, "horizon {}", k.horizon);
    assert_eq!(k.bands.len(), 5);
}

#[test]
fn look_haze_ratio_drops_with_fog() {
    let clear = scene(800, 450, 200, 0.0, [150.0, 120.0, 70.0], [60.0, 70.0, 95.0], 2);
    let foggy = scene(800, 450, 200, 1.2, [150.0, 120.0, 70.0], [60.0, 70.0, 95.0], 2);
    let o = super::look::Opts { horizon: Some(200.0 / 450.0), ..Default::default() };
    let kc = super::look::analyze(&clear, &o).unwrap();
    let kf = super::look::analyze(&foggy, &o).unwrap();
    let (hc, hf) = (kc.haze.unwrap(), kf.haze.unwrap());
    assert!(hc > 0.7, "clear haze {hc}");
    assert!(hf < 0.35, "foggy haze {hf}");
}

#[test]
fn look_split_is_warm_over_cool() {
    let warm = scene(800, 450, 200, 0.0, [205.0, 150.0, 80.0], [55.0, 65.0, 110.0], 3);
    let flat = scene(800, 450, 200, 0.0, [150.0, 150.0, 150.0], [70.0, 70.0, 70.0], 3);
    let o = super::look::Opts { horizon: Some(200.0 / 450.0), ..Default::default() };
    let sw = super::look::analyze(&warm, &o).unwrap().split.unwrap();
    let sf = super::look::analyze(&flat, &o).unwrap().split.unwrap();
    assert!(sw > 20.0, "warm split {sw}");
    assert!(sf.abs() < 3.0, "gray split {sf}");
}

#[test]
fn look_refuses_tiny_images_and_reports_missing_ground() {
    let tiny = image::RgbImage::new(40, 40);
    assert!(super::look::analyze(&tiny, &Default::default()).is_err());
    let img = scene(800, 450, 420, 0.0, [150.0, 120.0, 70.0], [60.0, 70.0, 95.0], 4);
    let o = super::look::Opts { horizon: Some(420.0 / 450.0), ..Default::default() };
    let k = super::look::analyze(&img, &o).unwrap();
    assert!(k.haze.is_none());
    assert!(!k.notes.is_empty());
}

#[test]
fn look_keeps_near_bands_on_small_images() {
    // A 386 x 172 panel: the 1-2% band rounds to one row and must still count.
    let img = scene(386, 172, 73, 0.0, [150.0, 120.0, 70.0], [60.0, 70.0, 95.0], 5);
    let k = super::look::analyze(&img, &super::look::Opts { horizon: Some(73.0 / 172.0), ..Default::default() }).unwrap();
    assert!(k.bands.len() >= 4, "{} bands", k.bands.len());
    assert!(k.haze.is_some());
}
