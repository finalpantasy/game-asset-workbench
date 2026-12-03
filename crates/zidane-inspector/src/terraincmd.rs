//! `gaw terrain`: heightfield erosion, procedural-tell checks, sections and hillshade drawings.
//! The math is in `wb_core::terrain`; argument parsing, file output and review sheets are here.
//! Inputs are never written; outputs go to a new or empty folder (or a new PNG for `shade`).
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;
use wb_core::terrain::artifacts::{self, Opts as AOpts};
use wb_core::terrain::draw::{auto_scale, decorate, shade, Canvas, OverlayMode, ShadeOpts};
use wb_core::terrain::erode::{self, Params};
use wb_core::terrain::field::{pair_paths, read_f32};
use wb_core::terrain::look;
use wb_core::terrain::section::{self, Opts as SOpts};
use wb_core::terrain::{synth, Field};

pub const TERRAIN_USAGE: &str = "  gaw terrain erode IN.hf.json --out-dir NEW_DIR [--mask M] [--seed N] [options]
      Hydraulic droplet erosion, then thermal (talus) erosion, deterministic for a seed (one core).
      Input is NAME.hf.json + NAME.f32 (float32 meters, z rows of x columns) or a 16-bit PNG with
      --min --max --cell. Writes eroded, deposition (m raised), change (signed m) and flow
      (upslope cells, MFD) fields as .f32 + .hf.json, erode-review.png (before, after, change,
      flow) and erode-report.json (volumes, max change, max change where the mask is 0, time).
      --mask M                 0..1 per cell (.hf.json, .f32 on the input grid, or PNG): scales every
                               change; cells at 0 never change
      --seed N                 default 1        --droplets N   default one per cell
      --life N                 steps per droplet (default 80)
      --inertia F (0.05)  --capacity F (2)  --min-slope F (0.01)  --erode F (0.25)  --deposit F (0.25)
      --evaporate F (0.01)  --gravity F (4)  --radius CELLS (3)
      --talus DEG              thermal talus angle (default 35)   --thermal-iters N (40, 0 = off)
      --thermal-rate F         share of the excess moved per iteration (0.5)
      --sea M                  sea level (else the header's seaLevel): droplets reaching it deposit and stop
      --png16                  also write eroded.png (16 bit, the input's height range)
  gaw terrain artifacts IN.hf.json --out-dir NEW_DIR [options]
      Finds the tells of procedural terrain and writes artifacts-report.json and
      artifacts-overlay.png (periodic windows yellow, straight ridges red and gullies blue, coast
      samples colored by beach width, too-even coast segments magenta). Exits 1 on FAIL.
      (a) periodic: windowed autocorrelation of curvature; FAIL when a repeat outside the central
          lobe reaches --periodic-max. --window CELLS (64, power of two)  --periodic-max F (0.5)
          --min-lag CELLS (3)
      (b) straight lines: thin curvature extremes at two scales, Hough, longest straight run.
          --line-min M (60 cells; the broad scale needs 3x)  --line-quantile F (0.7)
          --line-smooth CELLS (1.5; the broad scale is 3x)  --line-gap CELLS (2)
      (c) even coast (needs a sea level): beach band (sea to sea + --beach-h, 2 m) and shallows band
          (sea to sea - --shallow-d, 3 m) widths along the slope; CV per --segment M (200) square.
          FAIL when --coast-even-share (0.5) of segments have a CV under --coast-cv-min (0.15)
          in either band. --coast-max M (300) caps a band width.
      (d) relief on one scale: height spectrum in half-octave bands (tiles up to 256 cells, fields
          from 128). FAIL when a band has --scale-peak-max (2.0) times the energy of the bands one
          octave either side, or the spectral slope is under --scale-slope-min (2.5).
      --landform dunes         dune fields are one size by nature: the scale limit becomes 3x
                               (an explicit --scale-peak-max still wins)
          --sea M  --json (print the report)
  gaw terrain look CAPTURE.png --out-dir NEW_DIR [--reference REF.png] [--horizon F] [--ref-horizon F]
      Measures the dusk look of a landscape frame or photo, no pass or fail: (a) haze, how much of
      the near ground's color distance from the horizon sky is left 1-2% below the horizon (0 = fully
      faded into the sky), next to the far/near contrast; (b) light split, lit ground b* minus
      shadowed ground b* (positive = warm light over cool shadow). Distance comes from the angle
      below the horizon, so it assumes flat ground and a level camera. The horizon is found (detail
      rises, lightness drops) unless --horizon gives it as a share of the height from the top.
      --reference compares a second image on the same measures. Writes look-report.json and
      look-overlay.png (horizon red, sky sample cyan, ground bands green).
  gaw terrain section IN.hf.json --line \"x1,z1;x2,z2[;...]\" --out-dir NEW_DIR [options]
      Heights along a polyline in world meters, plus cross-sections perpendicular to it, each called
      crown, swale, side-slope or flat. Writes section.json (profile, crown and lowest point,
      grades, cross-sections) and section.png (map, long profile, overlaid cross-sections).
      --cross-step M (20, 0 = none)  --half-width M (40)  --step M (half a cell)  --tol M (0.25)
  gaw terrain shade IN.hf.json --out NEW.png [options]
      Hillshade with a land and water tint, contour lines, the coastline, a north arrow and a scale
      bar, for plans and reviews. Every terrain picture is north-up: larger z at the top, x to the right.
      --contour M (5, 0 = none)  --major N (every 5th line darker)  --scale PX_PER_CELL|auto (auto)
      --mask M                 tint a 0..1 mask orange
      --overlay MAP [--overlay-mode heat|log|diverging|tint]   a second map on the same grid (heat)
      --azimuth DEG (315)  --altitude DEG (45)  --zfactor F (1)  --sea M
  gaw terrain synth --kind island|noise|cone|bumps|trench|ring|ridged --out-dir NEW_DIR [--nx N --nz N --cell M --seed N]
      Writes a synthetic field (NAME.hf.json + .f32 + NAME-shade.png, NAME = the kind) to try the
      tools on: island, multi-scale noise, a cone, and four fields with a known tell (a sine-bump
      grid, a straight trench, a constant-width beach ring, one octave of ridged noise). Default 256 x 256 at 4 m.
  gaw terrain convert IN --out OUT [--min M --max M] [--cell M --origin X,Z --sea M]
      Between NAME.hf.json + .f32 and 16-bit grayscale PNG. PNG in needs --min --max --cell; PNG out
      maps --min..--max (default the field's range) to 0..65535 and prints the range used.";

const VALUE_OPTS: [&str; 48] = [
    "--out-dir", "--out", "--mask", "--seed", "--droplets", "--life", "--inertia", "--capacity", "--min-slope", "--erode", "--deposit", "--evaporate", "--gravity", "--radius", "--talus", "--thermal-iters",
    "--thermal-rate", "--sea", "--min", "--max", "--cell", "--origin", "--window", "--periodic-max", "--min-lag", "--line-min", "--line-quantile", "--line-smooth", "--line-gap", "--beach-h", "--shallow-d", "--segment",
    "--coast-cv-min", "--coast-even-share", "--coast-max", "--scale-peak-max", "--scale-slope-min", "--line", "--cross-step", "--half-width", "--step", "--tol", "--contour", "--major", "--scale", "--overlay", "--overlay-mode", "--kind",
];
const MORE_VALUE_OPTS: [&str; 10] = ["--azimuth", "--altitude", "--zfactor", "--nx", "--nz", "--name", "--landform", "--reference", "--horizon", "--ref-horizon"];

struct A<'a>(&'a [String]);

impl A<'_> {
    fn opt(&self, k: &str) -> Option<&str> {
        self.0.iter().position(|a| a == k).and_then(|i| self.0.get(i + 1)).map(String::as_str)
    }
    fn flag(&self, k: &str) -> bool {
        self.0.iter().any(|a| a == k)
    }
    fn num<T: std::str::FromStr>(&self, k: &str, d: T) -> Result<T, String>
    where
        T::Err: std::fmt::Display,
    {
        match self.opt(k) {
            None => Ok(d),
            Some(s) => s.parse::<T>().map_err(|e| format!("{k} {s}: {e}")),
        }
    }
    fn num_opt(&self, k: &str) -> Result<Option<f64>, String> {
        self.opt(k).map(|s| s.parse::<f64>().map_err(|e| format!("{k} {s}: {e}"))).transpose()
    }
    fn positionals(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut skip = false;
        for a in self.0 {
            if skip {
                skip = false;
                continue;
            }
            if VALUE_OPTS.contains(&a.as_str()) || MORE_VALUE_OPTS.contains(&a.as_str()) {
                skip = true;
            } else if !a.starts_with("--") {
                out.push(PathBuf::from(a));
            }
        }
        out
    }
    fn check_known(&self) -> Result<(), String> {
        for a in self.0 {
            if a.starts_with("--") && !VALUE_OPTS.contains(&a.as_str()) && !MORE_VALUE_OPTS.contains(&a.as_str()) && !["--png16", "--json"].contains(&a.as_str()) {
                return Err(format!("unknown option {a}; see `gaw help` (gaw terrain)"));
            }
        }
        Ok(())
    }
}

fn new_dir(p: &Path) -> Result<(), String> {
    if p.is_dir() && std::fs::read_dir(p).map(|mut r| r.next().is_some()).unwrap_or(false) {
        return Err(format!("{} is not empty: --out-dir must be new or empty", p.display()));
    }
    std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn out_dir(a: &A) -> Result<PathBuf, String> {
    let p = PathBuf::from(a.opt("--out-dir").ok_or("--out-dir NEW_DIR is required")?);
    new_dir(&p)?;
    Ok(p)
}

fn is_png(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

fn origin(a: &A) -> Result<Option<(f64, f64)>, String> {
    let Some(s) = a.opt("--origin") else { return Ok(None) };
    let v: Vec<&str> = s.split(',').collect();
    if v.len() != 2 {
        return Err(format!("--origin {s}: want X,Z"));
    }
    let x = v[0].trim().parse::<f64>().map_err(|e| format!("--origin: {e}"))?;
    let z = v[1].trim().parse::<f64>().map_err(|e| format!("--origin: {e}"))?;
    Ok(Some((x, z)))
}

/// The input field: `.hf.json`/`.f32`, or a PNG with --min --max --cell. --sea overrides.
fn load_input(a: &A) -> Result<(PathBuf, Field), String> {
    let p = a.positionals().into_iter().next().ok_or("give the input field: IN.hf.json (or a PNG with --min --max --cell)")?;
    let mut f = if is_png(&p) {
        let min = a.num_opt("--min")?.ok_or("a PNG input needs --min M --max M --cell M")?;
        let max = a.num_opt("--max")?.ok_or("a PNG input needs --max M")?;
        let cell = a.num_opt("--cell")?.ok_or("a PNG input needs --cell M")?;
        let mut f = Field::load_png(&p, min, max, cell)?;
        if let Some((x, z)) = origin(a)? {
            f.origin_x = x;
            f.origin_z = z;
        }
        f
    } else {
        Field::load(&p)?
    };
    if let Some(s) = a.num_opt("--sea")? {
        f.sea_level = Some(s);
    }
    Ok((p, f))
}

/// A second map on the input's grid: `.hf.json` (sizes must match), a bare `.f32`, or a PNG (0..1).
fn load_map(p: &Path, f: &Field) -> Result<Vec<f32>, String> {
    let n = f.nx * f.nz;
    if is_png(p) {
        let g = Field::load_png(p, 0.0, 1.0, f.cell)?;
        if (g.nx, g.nz) != (f.nx, f.nz) {
            return Err(format!("{}: {} x {}, the field is {} x {}", p.display(), g.nx, g.nz, f.nx, f.nz));
        }
        return Ok(g.h);
    }
    let (hdr, data) = pair_paths(p);
    if hdr.exists() {
        let g = Field::load(&hdr)?;
        if (g.nx, g.nz) != (f.nx, f.nz) {
            return Err(format!("{}: {} x {}, the field is {} x {}", p.display(), g.nx, g.nz, f.nx, f.nz));
        }
        return Ok(g.h);
    }
    read_f32(&data, n)
}

fn save_png(c: &Canvas, p: &Path) -> Result<(), String> {
    image::RgbaImage::from_raw(c.w as u32, c.h as u32, c.rgba.clone()).ok_or("image size")?.save(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn write_json(p: &Path, v: &serde_json::Value) -> Result<(), String> {
    std::fs::write(p, serde_json::to_vec_pretty(v).unwrap()).map_err(|e| format!("{}: {e}", p.display()))
}

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub fn terrain_cmd(args: &crate::Args) -> Result<(), String> {
    let all: &[String] = &args.0;
    let Some(sub) = all.first() else { return Err(format!("which terrain command?\n{TERRAIN_USAGE}")) };
    let a = A(&all[1..]);
    a.check_known()?;
    match sub.as_str() {
        "erode" => erode_cmd(&a),
        "artifacts" => artifacts_cmd(&a),
        "section" => section_cmd(&a),
        "shade" => shade_cmd(&a),
        "synth" => synth_cmd(&a),
        "convert" => convert_cmd(&a),
        "look" => look_cmd(&a),
        other => Err(format!("unknown terrain command `{other}`: erode, artifacts, look, section, shade, synth, convert\n{TERRAIN_USAGE}")),
    }
}

fn titled(c: &Canvas, title: &str) -> Canvas {
    let mut out = Canvas::new(c.w, c.h + 22, [242, 242, 238]);
    out.text(4, 6, title, 1, [20, 20, 20]);
    out.blit(c, 0, 22);
    out
}

fn grid2(panels: &[Canvas]) -> Canvas {
    let (w, h) = (panels.iter().map(|p| p.w).max().unwrap_or(1), panels.iter().map(|p| p.h).max().unwrap_or(1));
    let cols = 2;
    let rows = panels.len().div_ceil(cols);
    let mut out = Canvas::new(cols * w + (cols + 1) * 8, rows * h + (rows + 1) * 8, [242, 242, 238]);
    for (k, p) in panels.iter().enumerate() {
        out.blit(p, 8 + (k % cols) * (w + 8), 8 + (k / cols) * (h + 8));
    }
    out
}

fn erode_cmd(a: &A) -> Result<(), String> {
    let (inp, f) = load_input(a)?;
    let out = out_dir(a)?;
    let mask = a.opt("--mask").map(|m| load_map(Path::new(m), &f)).transpose()?;
    let d = Params::default();
    let p = Params {
        seed: a.num("--seed", d.seed)?,
        droplets: a.num("--droplets", d.droplets)?,
        max_life: a.num("--life", d.max_life)?,
        inertia: a.num("--inertia", d.inertia)?,
        capacity: a.num("--capacity", d.capacity)?,
        min_slope: a.num("--min-slope", d.min_slope)?,
        erode: a.num("--erode", d.erode)?,
        deposit: a.num("--deposit", d.deposit)?,
        evaporate: a.num("--evaporate", d.evaporate)?,
        gravity: a.num("--gravity", d.gravity)?,
        radius: a.num("--radius", d.radius)?,
        init_water: d.init_water,
        init_speed: d.init_speed,
        talus_deg: a.num("--talus", d.talus_deg)?,
        thermal_iters: a.num("--thermal-iters", d.thermal_iters)?,
        thermal_rate: a.num("--thermal-rate", d.thermal_rate)?,
    };
    let t0 = Instant::now();
    let res = erode::erode(&f, mask.as_deref(), &p)?;
    let t_erode = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let flow = erode::flow_accumulation(&res.field);
    let t_flow = t1.elapsed().as_secs_f64();
    let g = &res.field;
    let change: Vec<f32> = g.h.iter().zip(&f.h).map(|(b, a)| b - a).collect();
    let dep: Vec<f32> = change.iter().map(|&c| c.max(0.0)).collect();
    let area = f.cell * f.cell;
    let eroded_m3: f64 = change.iter().filter(|&&c| c < 0.0).map(|&c| -c as f64).sum::<f64>() * area;
    let deposited_m3: f64 = dep.iter().map(|&c| c as f64).sum::<f64>() * area;
    let max_abs = change.iter().fold(0.0f32, |m, &c| m.max(c.abs()));
    let max_cut = change.iter().fold(0.0f32, |m, &c| m.max(-c));
    let max_fill = change.iter().fold(0.0f32, |m, &c| m.max(c));
    let changed = change.iter().filter(|&&c| c != 0.0).count();
    let (mut mask0_cells, mut mask0_max, mut mask0_changed) = (0usize, 0.0f64, 0usize);
    if let Some(m) = &mask {
        for k in 0..m.len() {
            if m[k] <= 0.0 {
                mask0_cells += 1;
                if g.h[k].to_bits() != f.h[k].to_bits() {
                    mask0_changed += 1;
                    mask0_max = mask0_max.max(((g.h[k] - f.h[k]) as f64).abs().max(f64::MIN_POSITIVE));
                }
            }
        }
    }
    g.save(&out.join("eroded"))?;
    g.like(dep.clone()).save(&out.join("deposition"))?;
    g.like(change.clone()).save(&out.join("change"))?;
    g.like(flow.clone()).save(&out.join("flow"))?;
    let (lo, hi) = f.min_max();
    if a.flag("--png16") {
        g.save_png16(&out.join("eroded.png"), lo as f64, hi as f64)?;
    }
    // Review sheet: before, after, change on after, flow on after.
    let scale = auto_scale(&f, 480);
    let contour = nice_interval((hi - lo) as f64);
    let so = |ov| ShadeOpts { scale, contour, overlay: ov, ..Default::default() };
    let shade = |field: &Field, o: &ShadeOpts| {
        let mut c = shade(field, o);
        decorate(&mut c, field, o.scale as f64);
        c
    };
    let before = titled(&shade(&f, &so(None)), &format!("BEFORE  CONTOUR {contour} M"));
    let after = titled(&shade(g, &so(None)), "AFTER EROSION");
    let ch = titled(&shade(g, &ShadeOpts { contour: 0.0, ..so(Some((&change, OverlayMode::Diverging))) }), &format!("CHANGE  RED CUT TO {max_cut:.2} M  BLUE FILL TO {max_fill:.2} M"));
    let fl = titled(&shade(g, &ShadeOpts { contour: 0.0, ..so(Some((&flow, OverlayMode::Log))) }), "FLOW ACCUMULATION  LOG");
    let mut panels = vec![before, after, ch, fl];
    if let Some(m) = &mask {
        panels.push(titled(&shade(&f, &ShadeOpts { contour: 0.0, ..so(Some((m, OverlayMode::Tint))) }), "MASK  ORANGE = ERODES"));
    }
    save_png(&grid2(&panels), &out.join("erode-review.png"))?;
    let elapsed = t0.elapsed().as_secs_f64();
    let report = json!({
        "gaw_terrain_erode": 1,
        "input": inp.display().to_string(),
        "grid": f.header_json(),
        "mask": a.opt("--mask"),
        "params": {"seed": p.seed, "droplets": if p.droplets == 0 { f.nx * f.nz } else { p.droplets }, "max_life": p.max_life, "inertia": p.inertia, "capacity": p.capacity, "min_slope": p.min_slope, "erode": p.erode, "deposit": p.deposit, "evaporate": p.evaporate, "gravity": p.gravity, "radius_cells": p.radius, "talus_deg": p.talus_deg, "thermal_iters": p.thermal_iters, "thermal_rate": p.thermal_rate},
        "volume_eroded_m3": r3(eroded_m3),
        "volume_deposited_m3": r3(deposited_m3),
        "max_change_m": r3(max_abs as f64),
        "max_cut_m": r3(max_cut as f64),
        "max_fill_m": r3(max_fill as f64),
        "cells_changed": changed,
        "mask0_cells": mask0_cells,
        "mask0_cells_changed": mask0_changed,
        "max_change_where_mask0_m": mask0_max,
        "droplets": {"run": res.stats.droplets_run, "started_in_sea": res.stats.droplets_started_in_sea, "steps": res.stats.droplet_steps, "stopped_at_sea": res.stats.stopped_at_sea, "left_grid": res.stats.left_grid},
        "hydraulic": {"eroded_m3": r3(res.stats.hydraulic_eroded_m3), "deposited_m3": r3(res.stats.hydraulic_deposited_m3), "lost_to_sea_m3": r3(res.stats.lost_to_sea_m3), "lost_off_grid_m3": r3(res.stats.lost_off_grid_m3)},
        "thermal_moved_m3": r3(res.stats.thermal_moved_m3),
        "flow_units": "upslope cells (multiply by cell^2 for m2)",
        "flow_max_cells": flow.iter().fold(0.0f32, |m, &v| m.max(v)),
        "time_s": {"erode": r3(t_erode), "flow": r3(t_flow), "total": r3(elapsed)},
        "files": ["eroded.hf.json", "deposition.hf.json", "change.hf.json", "flow.hf.json", "erode-review.png"],
    });
    write_json(&out.join("erode-report.json"), &report)?;
    println!("eroded {} x {} at {} m: {} droplets in {:.2} s (total {:.2} s)", f.nx, f.nz, f.cell, res.stats.droplets_run, t_erode, elapsed);
    println!("  eroded {:.0} m3, deposited {:.0} m3, max cut {:.2} m, max fill {:.2} m", eroded_m3, deposited_m3, max_cut, max_fill);
    if mask.is_some() {
        println!("  mask 0 cells: {mask0_cells}, changed {mask0_changed}, max change {mask0_max}");
    }
    println!("wrote {}", out.display());
    if mask0_changed > 0 {
        return Err(format!("{mask0_changed} cells with mask 0 changed; this is a bug, report it"));
    }
    Ok(())
}

/// A round contour interval giving about 12 to 30 lines over the range.
fn nice_interval(range: f64) -> f64 {
    let raw = (range / 20.0).max(0.1);
    let mag = 10f64.powf(raw.log10().floor());
    let n = raw / mag;
    let k = if n < 1.5 { 1.0 } else if n < 3.5 { 2.0 } else if n < 7.5 { 5.0 } else { 10.0 };
    k * mag
}

fn artifacts_cmd(a: &A) -> Result<(), String> {
    let (inp, f) = load_input(a)?;
    let out = out_dir(a)?;
    let d = AOpts::default();
    let o = AOpts {
        window: a.num("--window", d.window)?,
        periodic_max: a.num("--periodic-max", d.periodic_max)?,
        min_lag: a.num("--min-lag", d.min_lag)?,
        line_min_m: a.num_opt("--line-min")?,
        line_quantile: a.num("--line-quantile", d.line_quantile)?,
        line_smooth: a.num("--line-smooth", d.line_smooth)?,
        line_gap: a.num("--line-gap", d.line_gap)?,
        sea: None,
        beach_h: a.num("--beach-h", d.beach_h)?,
        shallow_d: a.num("--shallow-d", d.shallow_d)?,
        segment_m: a.num("--segment", d.segment_m)?,
        coast_cv_min: a.num("--coast-cv-min", d.coast_cv_min)?,
        coast_even_share: a.num("--coast-even-share", d.coast_even_share)?,
        coast_max_m: a.num("--coast-max", d.coast_max_m)?,
        scale_peak_max: a.num("--scale-peak-max", landform_peak_max(a, d.scale_peak_max)?)?,
        scale_slope_min: a.num("--scale-slope-min", d.scale_slope_min)?,
    };
    let t0 = Instant::now();
    let r = artifacts::analyze(&f, &o)?;
    let mut rep = artifacts::report_json(&f, &r, &o);
    rep["input"] = json!(inp.display().to_string());
    rep["time_s"] = json!(r3(t0.elapsed().as_secs_f64()));
    write_json(&out.join("artifacts-report.json"), &rep)?;
    save_png(&artifacts::overlay(&f, &r, auto_scale(&f, 700)), &out.join("artifacts-overlay.png"))?;
    let pf = |b: bool| if b { "PASS" } else { "FAIL" };
    println!("{} periodic: {} windows, max repeat strength {:.2} (limit {}), {} findings", pf(r.periodic_pass), r.windows_checked, r.periodic_max, o.periodic_max, r.periodic.len());
    if let Some(p) = r.periodic.first() {
        let (x, z) = f.to_world(p.x0 as f64 + p.side as f64 / 2.0, p.z0 as f64 + p.side as f64 / 2.0);
        println!("       strongest at ({x:.0}, {z:.0}): repeats every {:.1} m toward {:.0} deg", p.wavelength_m, p.direction_deg);
    }
    println!("{} lines: {} straight runs of {:.0} m or more, longest {:.0} m", pf(r.lines_pass), r.lines.len(), r.line_min_m, r.longest_line_m);
    match &r.coast {
        None => println!("SKIP coast: no sea level (give --sea or seaLevel in the header)"),
        Some(c) => println!(
            "{} coast: {} samples, {} segments; median CV beach {} shallows {}; too even: beach {:.0}%, shallows {:.0}% (fail at {:.0}%)",
            pf(c.pass),
            c.samples.len(),
            c.segments.len(),
            c.median_beach_cv.map(|v| format!("{v:.2}")).unwrap_or("-".into()),
            c.median_shallow_cv.map(|v| format!("{v:.2}")).unwrap_or("-".into()),
            c.share_even_beach * 100.0,
            c.share_even_shallow * 100.0,
            o.coast_even_share * 100.0
        ),
    }
    let s = &r.scale;
    match &s.skipped {
        Some(why) => println!("SKIP scale: {why}"),
        None => println!(
            "{} scale: strongest band {:.2}x its neighbors at {:.0} m (limit {}x); spectral slope {:.2} (floor {})",
            pf(s.pass()),
            s.peak_ratio,
            s.peak_wavelength_m,
            o.scale_peak_max,
            s.slope,
            o.scale_slope_min
        ),
    }
    if a.flag("--json") {
        println!("{}", serde_json::to_string_pretty(&rep).unwrap());
    }
    println!("{}", if r.pass() { "ARTIFACTS PASS" } else { "ARTIFACTS FAIL" });
    println!("wrote {}", out.display());
    if !r.pass() {
        std::process::exit(1);
    }
    Ok(())
}

/// The scale limit for `--landform`: dunes are one size by nature (Namib 2.3x at 1.3 km).
fn landform_peak_max(a: &A, default: f64) -> Result<f64, String> {
    match a.opt("--landform") {
        None | Some("any") => Ok(default),
        Some("dunes") => Ok(3.0),
        Some(o) => Err(format!("--landform {o}: any or dunes")),
    }
}

fn load_rgb(p: &Path) -> Result<image::RgbImage, String> {
    Ok(image::open(p).map_err(|e| format!("{}: {e}", p.display()))?.to_rgb8())
}

fn look_line(k: &look::Look) -> String {
    let f = |v: Option<f64>, d: usize| v.map(|x| format!("{x:.d$}")).unwrap_or("-".into());
    format!(
        "horizon {:.2}, haze {}, far contrast {}x near, split {}",
        k.horizon,
        f(k.haze, 2),
        f(k.haze_contrast, 2),
        k.split.map(|x| format!("{x:+.1}")).unwrap_or("-".into())
    )
}

fn look_cmd(a: &A) -> Result<(), String> {
    let inp = a.positionals().into_iter().next().ok_or("give the capture: CAPTURE.png (or .jpg)")?;
    let out = out_dir(a)?;
    let img = load_rgb(&inp)?;
    let o = look::Opts { horizon: a.num_opt("--horizon")?, ..Default::default() };
    let k = look::analyze(&img, &o)?;
    let mut rep = json!({ "gaw_terrain_look": 1, "input": inp.display().to_string(), "capture": look::report_json(&k) });
    save_png(&look::overlay(&img, &k), &out.join("look-overlay.png"))?;
    println!(
        "horizon {:.2} of the height from the top ({})",
        k.horizon,
        if k.horizon_auto { "found; set with --horizon" } else { "from --horizon" }
    );
    match (k.haze, k.haze_contrast) {
        (Some(h), Some(c)) => {
            println!("haze {h:.2}: far ground (1-2% below the horizon) keeps {h:.2} of the near ground's color distance from the horizon sky (0 = faded into the sky)");
            println!("       far contrast {c:.2}x near (perspective raises this on flat ground; haze lowers it)");
        }
        _ => println!("haze -: too little ground below the horizon"),
    }
    match (k.split, &k.lit_lab, &k.shadow_lab) {
        (Some(s), Some(l), Some(d)) => println!("light split {s:+.1}: lit ground b* {:+.1}, shadow b* {:+.1} (positive = warm light over cool shadow)", l[2], d[2]),
        _ => println!("light split -: too little ground"),
    }
    for n in &k.notes {
        println!("note: {n}");
    }
    if let Some(rp) = a.opt("--reference") {
        let rp = PathBuf::from(rp);
        let rimg = load_rgb(&rp)?;
        let ro = look::Opts { horizon: a.num_opt("--ref-horizon")?, ..Default::default() };
        let rk = look::analyze(&rimg, &ro)?;
        save_png(&look::overlay(&rimg, &rk), &out.join("look-reference-overlay.png"))?;
        println!("reference {}: {}", rp.display(), look_line(&rk));
        let d = |x: Option<f64>, y: Option<f64>| x.zip(y).map(|(x, y)| x - y);
        let (dh, ds) = (d(k.haze, rk.haze), d(k.split, rk.split));
        println!(
            "capture minus reference: haze {}, split {}",
            dh.map(|v| format!("{v:+.2}")).unwrap_or("-".into()),
            ds.map(|v| format!("{v:+.1}")).unwrap_or("-".into())
        );
        for n in &rk.notes {
            println!("note (reference): {n}");
        }
        rep["reference_input"] = json!(rp.display().to_string());
        rep["reference"] = look::report_json(&rk);
        rep["difference"] = json!({ "haze": dh.map(|v| r3(v)), "split": ds.map(|v| r3(v)) });
    }
    write_json(&out.join("look-report.json"), &rep)?;
    if a.flag("--json") {
        println!("{}", serde_json::to_string_pretty(&rep).unwrap());
    }
    println!("wrote {}", out.display());
    Ok(())
}

fn section_cmd(a: &A) -> Result<(), String> {
    let (inp, f) = load_input(a)?;
    let line = section::parse_line(a.opt("--line").ok_or("--line \"x1,z1;x2,z2\" (world meters) is required")?)?;
    let out = out_dir(a)?;
    let d = SOpts::default();
    let o = SOpts { step_m: a.num_opt("--step")?, cross_step_m: a.num("--cross-step", d.cross_step_m)?, half_width_m: a.num("--half-width", d.half_width_m)?, tol_m: a.num("--tol", d.tol_m)? };
    let sec = section::section(&f, &line, &o)?;
    let mut rep = section::report_json(&f, &sec, &o);
    rep["input"] = json!(inp.display().to_string());
    write_json(&out.join("section.json"), &rep)?;
    save_png(&section::plot(&f, &sec), &out.join("section.png"))?;
    let s = &rep["profile_summary"];
    println!("section {:.0} m: crown {:.2} m at s {:.1} ({:.1}, {:.1}); lowest {:.2} m; max grade {:.1}%", s["length_m"].as_f64().unwrap_or(0.0), s["crown"]["h"].as_f64().unwrap_or(0.0), s["crown"]["s"].as_f64().unwrap_or(0.0), s["crown"]["x"].as_f64().unwrap_or(0.0), s["crown"]["z"].as_f64().unwrap_or(0.0), s["lowest"]["h"].as_f64().unwrap_or(0.0), s["max_grade_pct"].as_f64().unwrap_or(0.0));
    let mut counts = std::collections::BTreeMap::new();
    for c in &sec.crosses {
        *counts.entry(c.shape).or_insert(0usize) += 1;
    }
    println!("  {} cross-sections: {}", sec.crosses.len(), counts.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", "));
    println!("wrote {}", out.display());
    Ok(())
}

fn shade_cmd(a: &A) -> Result<(), String> {
    let (_, f) = load_input(a)?;
    let out = PathBuf::from(a.opt("--out").ok_or("--out NEW.png is required")?);
    if out.exists() {
        return Err(format!("{} exists: --out must be a new file", out.display()));
    }
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let scale = match a.opt("--scale") {
        None | Some("auto") => auto_scale(&f, 900),
        Some(s) => s.parse::<usize>().map_err(|e| format!("--scale {s}: {e}"))?.clamp(1, 16),
    };
    let overlay = match (a.opt("--overlay"), a.opt("--mask")) {
        (Some(_), Some(_)) => return Err("give --overlay or --mask, not both".into()),
        (Some(p), None) => Some((load_map(Path::new(p), &f)?, OverlayMode::parse(a.opt("--overlay-mode").unwrap_or("heat"))?)),
        (None, Some(p)) => Some((load_map(Path::new(p), &f)?, OverlayMode::Tint)),
        _ => None,
    };
    let o = ShadeOpts {
        scale,
        contour: a.num("--contour", 5.0)?,
        major_every: a.num("--major", 5)?,
        azimuth: a.num("--azimuth", 315.0)?,
        altitude: a.num("--altitude", 45.0)?,
        zfactor: a.num("--zfactor", 1.0)?,
        overlay: overlay.as_ref().map(|(v, m)| (v.as_slice(), *m)),
    };
    let mut pic = shade(&f, &o);
    decorate(&mut pic, &f, o.scale as f64);
    save_png(&pic, &out)?;
    let (lo, hi) = f.min_max();
    println!("shaded {} x {} at {} m ({} px per cell), heights {lo:.2} to {hi:.2} m, contours every {} m", f.nx, f.nz, f.cell, scale, o.contour);
    println!("wrote {}", out.display());
    Ok(())
}

fn synth_cmd(a: &A) -> Result<(), String> {
    let kind = a.opt("--kind").ok_or_else(|| format!("--kind is required: {}", synth::KINDS.join(", ")))?;
    let out = out_dir(a)?;
    let nx: usize = a.num("--nx", 256)?;
    let nz: usize = a.num("--nz", 256)?;
    let cell: f64 = a.num("--cell", 4.0)?;
    let seed: u64 = a.num("--seed", 1)?;
    if nx < 16 || nz < 16 || !(cell > 0.0) {
        return Err("need --nx and --nz of at least 16 and --cell > 0".into());
    }
    let mut f = synth::make(kind, nx, nz, cell, seed)?;
    if let Some((x, z)) = origin(a)? {
        f.origin_x = x;
        f.origin_z = z;
    }
    if let Some(s) = a.num_opt("--sea")? {
        f.sea_level = Some(s);
    }
    let name = a.opt("--name").unwrap_or(kind);
    let (hdr, _) = f.save(&out.join(name))?;
    let (lo, hi) = f.min_max();
    save_png(&shade(&f, &ShadeOpts { scale: auto_scale(&f, 600), contour: nice_interval((hi - lo) as f64), ..Default::default() }), &out.join(format!("{name}-shade.png")))?;
    println!("synth {kind}: {nx} x {nz} at {cell} m, heights {lo:.2} to {hi:.2} m, sea {:?}", f.sea_level);
    println!("wrote {}", hdr.display());
    Ok(())
}

fn convert_cmd(a: &A) -> Result<(), String> {
    let (_, f) = load_input(a)?;
    let out = PathBuf::from(a.opt("--out").ok_or("--out OUT (.png or .hf.json) is required")?);
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    if is_png(&out) {
        if out.exists() {
            return Err(format!("{} exists: --out must be a new file", out.display()));
        }
        let (lo, hi) = f.min_max();
        let (min, max) = (a.num_opt("--min")?.unwrap_or(lo as f64), a.num_opt("--max")?.unwrap_or(hi as f64));
        f.save_png16(&out, min, max)?;
        println!("wrote {} (16 bit, --min {min} --max {max} --cell {}, origin {},{})", out.display(), f.cell, f.origin_x, f.origin_z);
    } else {
        let (hdr, data) = pair_paths(&out);
        if hdr.exists() || data.exists() {
            return Err(format!("{} or its .f32 exists: --out must be new", hdr.display()));
        }
        f.save(&out)?;
        println!("wrote {} and {}", hdr.display(), data.display());
    }
    Ok(())
}
