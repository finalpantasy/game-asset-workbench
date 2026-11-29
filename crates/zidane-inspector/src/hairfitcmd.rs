//! Compare measured visible hair samples with replacement geometry in glTF bind space.
use crate::{output, Args};
use image::{Rgba, RgbaImage};
use serde_json::json;
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};
use wb_core::{
    bvh::Bvh,
    geom::{self, V3},
    Model,
};

pub const USAGE: &str =
    "  gaw hair-fit CARDS.glb --visible MEASURE/visible.bin --out-dir NEW_DIR [--mesh NAME]
      Measures how much of gaw locks' visible stock surface the replacement geometry reaches
      in bind space. Also measures candidate area away from the stock samples. Reports worst
      points and writes front, right and top maps in hair-fit.png. Alpha paint is not scored.
      --reach DIST        maximum distance in model units (default 1% of the measured diagonal)
      --min-cover PCT     minimum coverage in percent for exit status 0
      --sample-step N    score coverage on every Nth measured sample (default 1)
      --mesh NAME        score one named mesh on an assembled GLB";

fn option<T: std::str::FromStr>(args: &Args, flag: &str, default: T) -> Result<T, String> {
    match args.opt(flag) {
        Some(value) => value
            .parse()
            .map_err(|_| format!("{flag}: invalid value {value}")),
        None => Ok(default),
    }
}

fn read_points(path: &Path) -> Result<Vec<V3>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.is_empty() || bytes.len() % 12 != 0 {
        return Err("visible.bin needs triples of little-endian f32 values".into());
    }
    let mut points = Vec::with_capacity(bytes.len() / 12);
    for (i, row) in bytes.chunks_exact(12).enumerate() {
        let p: V3 =
            std::array::from_fn(|k| f32::from_le_bytes(row[k * 4..k * 4 + 4].try_into().unwrap()));
        if p.iter().any(|v| !v.is_finite()) {
            return Err(format!(
                "visible.bin contains a non-finite coordinate at point {i}"
            ));
        }
        points.push(p);
    }
    Ok(points)
}

fn d2(a: V3, b: V3) -> f32 {
    let v = geom::sub(a, b);
    geom::dot(v, v)
}

struct Face {
    corners: [V3; 3],
    mesh: usize,
    face: usize,
    area: f32,
}

fn faces(model: &Model, named: Option<&str>) -> Result<Vec<Face>, String> {
    let keep: Vec<_> = model
        .meshes
        .iter()
        .enumerate()
        .filter(|(i, m)| {
            named.map_or_else(
                || {
                    model.meshes.len() == 1
                        || crate::graftcmd::is_hair(&m.name)
                        || (m.name == "mesh2" && model.atlas_name(*i).starts_with("98_2"))
                },
                |name| m.name == name,
            )
        })
        .collect();
    if keep.is_empty() || named.is_some() && keep.len() != 1 {
        return Err("could not find the replacement hair mesh; pass --mesh NAME".into());
    }
    let mut faces = Vec::new();
    for (mesh, m) in keep {
        for (face, t) in m.tris.iter().enumerate() {
            let [a, b, c] = t.map(|v| m.pos[v as usize]);
            let area = geom::len(geom::cross(geom::sub(b, a), geom::sub(c, a))) * 0.5;
            if area.is_finite() && area > 1e-12 {
                faces.push(Face {
                    corners: [a, b, c],
                    mesh,
                    face,
                    area,
                });
            }
        }
    }
    if faces.is_empty() {
        return Err("selected hair has no nondegenerate triangles".into());
    }
    Ok(faces)
}

const REACHED: Rgba<u8> = Rgba([87, 178, 143, 255]);
const MISS: Rgba<u8> = Rgba([240, 109, 93, 255]);
const EXTRA: Rgba<u8> = Rgba([140, 176, 255, 255]);

fn map(points: &[V3], dist: &[f32], excess: &[V3], reach: f32) -> RgbaImage {
    const SIZE: u32 = 300;
    const BORDER: u32 = 16;
    let mut out = RgbaImage::from_pixel(SIZE * 3, SIZE, Rgba([25, 29, 36, 255]));
    let (lo, hi) = geom::bounds(points.iter().chain(excess));
    let center = geom::lerp(lo, hi, 0.5);
    let span = geom::sub(hi, lo).into_iter().fold(1e-5, f32::max);
    let scale = (SIZE - 2 * BORDER) as f32 / span;
    for (panel, [x, y]) in [[0, 1], [2, 1], [0, 2]].into_iter().enumerate() {
        let project = |p: V3| {
            (
                (SIZE as f32 * 0.5 + (p[x] - center[x]) * scale) as u32 + panel as u32 * SIZE,
                (SIZE as f32 * 0.5 - (p[y] - center[y]) * scale) as u32,
            )
        };
        for (&p, &d) in points.iter().zip(dist) {
            let (u, v) = project(p);
            let px = out.get_pixel_mut(u, v);
            if d > reach {
                *px = MISS;
            } else if *px != MISS {
                *px = REACHED;
            }
        }
        for &p in excess {
            let (u, v) = project(p);
            if *out.get_pixel(u, v) != MISS {
                out.put_pixel(u, v, EXTRA);
            }
        }
    }
    out
}

pub fn run(args: &Args) -> Result<u8, String> {
    let mut words = args.0.iter();
    let model_path = words.next().filter(|s| !s.starts_with('-')).ok_or(USAGE)?;
    let mut seen = std::collections::HashSet::new();
    while let Some(flag) = words.next() {
        if ![
            "--visible",
            "--out-dir",
            "--mesh",
            "--reach",
            "--min-cover",
            "--sample-step",
        ]
        .contains(&flag.as_str())
        {
            return Err(format!("unknown hair-fit option {flag}"));
        }
        if !seen.insert(flag) {
            return Err(format!("use one {flag}"));
        }
        words
            .next()
            .filter(|s| !s.starts_with("--"))
            .ok_or_else(|| format!("{flag} needs a value"))?;
    }
    let sample_path = Path::new(
        args.opt("--visible")
            .ok_or("--visible needs gaw locks' visible.bin")?,
    );
    let out = crate::relayoutjob::check_dir(&PathBuf::from(args.opt("--out-dir").ok_or(USAGE)?))?;
    let step: usize = option(args, "--sample-step", 1)?;
    let gate: f32 = option(args, "--min-cover", 0.)?;
    if step == 0 || !(0.0..=100.0).contains(&gate) {
        return Err("--min-cover must be 0..100 and --sample-step must be at least 1".into());
    }
    let all_points = read_points(sample_path)?;
    let (lo, hi) = geom::bounds(all_points.iter());
    let points: Vec<_> = all_points.iter().copied().step_by(step).collect();
    let reach: f32 = option(args, "--reach", (geom::dist(lo, hi) * 0.01).max(1e-5))?;
    if !reach.is_finite() || reach <= 0. {
        return Err("--reach needs a positive finite distance".into());
    }
    let model = Model::open(Path::new(model_path))?;
    let faces = faces(&model, args.opt("--mesh"))?;
    let surface = Bvh::build(
        &faces
            .iter()
            .map(|f| geom::bounds(f.corners.iter()))
            .collect::<Vec<_>>(),
    );
    let distance: Vec<_> = points
        .iter()
        .map(|&p| {
            surface
                .nearest(p, |i| {
                    let [a, b, c] = faces[i as usize].corners;
                    d2(p, geom::closest_on_tri(p, a, b, c).0)
                })
                .unwrap()
                .1
                .sqrt()
        })
        .collect();
    let covered = distance.iter().filter(|&&d| d <= reach).count();
    let coverage = 100.0 * covered as f32 / points.len() as f32;
    let mut worst_points: Vec<_> = (0..points.len()).filter(|&i| distance[i] > reach).collect();
    worst_points.sort_unstable_by(|&a, &b| distance[b].total_cmp(&distance[a]).then(a.cmp(&b)));

    // Four area-weighted barycentric probes per face. These locate overhangs without giving a
    // small and heavily tessellated region more weight than larger strips.
    let reference = Bvh::build(&all_points.iter().map(|&p| (p, p)).collect::<Vec<_>>());
    let mut excess = Vec::new();
    let mut excess_area = 0f64;
    let mut worst_faces = Vec::new();
    for f in &faces {
        let [a, b, c] = f.corners;
        let mut worst = 0f32;
        for [u, v, w] in [
            [1. / 3.; 3],
            [0.70, 0.15, 0.15],
            [0.15, 0.70, 0.15],
            [0.15, 0.15, 0.70],
        ] {
            let p = geom::add(
                geom::add(geom::scale(a, u), geom::scale(b, v)),
                geom::scale(c, w),
            );
            let d = reference
                .nearest(p, |i| d2(p, all_points[i as usize]))
                .unwrap()
                .1
                .sqrt();
            worst = worst.max(d);
            if d > reach {
                excess.push(p);
                excess_area += f.area as f64 * 0.25;
            }
        }
        if worst > reach {
            worst_faces.push((worst, f.mesh, f.face));
        }
    }
    worst_faces
        .sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let total_area = faces.iter().map(|f| f.area as f64).sum::<f64>();
    let pass = coverage >= gate;
    let report = json!({
        "kind": "bind-space hair fit", "candidate": model_path, "visible": sample_path,
        "coverage_pct": coverage, "covered": covered, "samples_scored": points.len(),
        "samples_available": all_points.len(), "sample_step": step, "reach": reach,
        "pass": pass, "min_cover_pct": gate, "probe_area_outside_pct": 100. * excess_area / total_area,
        "worst_misses": worst_points.into_iter().take(24).map(|i| json!({
            "xyz": points[i], "distance": distance[i], "source_sample": i * step,
        })).collect::<Vec<_>>(),
        "worst_candidate_faces": worst_faces.into_iter().take(24).map(|(d, mi, ti)| json!({
            "mesh": model.meshes[mi].name, "triangle": ti, "probe_distance": d,
        })).collect::<Vec<_>>(),
        "map": "hair-fit.png",
        "map_legend": {"green": "covered sample", "red": "missed sample", "blue": "candidate probe outside reach"}
    });
    let mut image = Cursor::new(Vec::new());
    map(&points, &distance, &excess, reach)
        .write_to(&mut image, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let data = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
    output::write_new(
        &out.join("hair-fit.png"),
        image.get_ref().as_slice(),
        image.get_ref().len() as u64,
    )?;
    output::write_new(
        &out.join("hair-fit.json"),
        data.as_slice(),
        data.len() as u64,
    )?;
    println!(
        "{coverage:.2}% of {}/{} measured samples within {reach:.5} model units",
        points.len(),
        all_points.len()
    );
    println!("wrote {}", out.join("hair-fit.json").display());
    Ok(if pass { 0 } else { 1 })
}
