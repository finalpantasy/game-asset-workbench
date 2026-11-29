//! Mesh winding and competing painted directions visible in a close-up.
use super::{
    attach_pixels, grid_groups, mesh_tex, push_box, tile_pixels, Defect, Keep, Kind, Load, Screen,
    SharpOut, ShotCtx, Topo,
};
use crate::{geom, Model, Texture};
use std::{collections::BTreeMap, sync::OnceLock};

pub const CONFLICT_LIMIT: f64 = 0.30;

#[derive(Default)]
struct Winding {
    checked: usize,
    paired: usize,
    offset_back: usize,
    bad: Vec<(usize, String, f64)>,
}

type WeldedFace = ([usize; 3], geom::V3);

fn offset_back_faces(
    mesh: &crate::model::Mesh,
    normals: &[[f64; 3]],
    faces: &[Option<WeldedFace>],
) -> Vec<bool> {
    let mut backs = vec![false; faces.len()];
    if mesh.uv.len() != mesh.pos.len() || normals.len() != mesh.pos.len() {
        return backs;
    }
    let (lo, hi) = geom::bounds(mesh.pos.iter());
    let reach = geom::dist(lo, hi) * 0.034;
    let uv = |v: u32| mesh.uv[v as usize].map(|u| (u as f64 * 1_000_000.).round() as i64);
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (i, &t) in mesh.tris.iter().enumerate() {
        let Some((_, n)) = faces[i] else { continue };
        let mut t = t.map(|v| (uv(v), v as usize));
        t.sort_unstable();
        let key = t.map(|v| v.0);
        if key[0] != key[1] && key[1] != key[2] {
            groups.entry(key).or_default().push((i, n, t.map(|v| v.1)));
        }
    }
    for entries in groups
        .values()
        .filter(|entries| entries.len() > 1 && entries.len() <= 12)
    {
        for (i, (a, n, x)) in entries.iter().enumerate() {
            for (b, m, y) in &entries[i + 1..] {
                if geom::dot(*n, *m) > -0.65 {
                    continue;
                }
                if !x.iter().zip(y).all(|(&v, &w)| {
                    geom::dist(mesh.pos[v], mesh.pos[w]) <= reach
                        && (0..3).all(|k| (normals[v][k] - normals[w][k]).abs() <= 0.035)
                }) {
                    continue;
                }
                // Lockkit solidify keeps the front's paint and authored normals on the thin back.
                // Still include both in edge checks, which test their geometric winding.
                for (&f, &geom_normal, &vertices) in [(a, n, x), (b, m, y)] {
                    let normal = vertices
                        .into_iter()
                        .map(|i| normals[i].map(|v| v as f32))
                        .fold([0.; 3], geom::add);
                    if geom::dot(geom::norm(normal), geom_normal) < -0.35 {
                        backs[f] = true;
                    }
                }
            }
        }
    }
    backs
}

fn winding_for(
    mesh: &crate::model::Mesh,
    normals: Option<&[[f64; 3]]>,
    keep: &[bool],
    double_sided: bool,
) -> Winding {
    let mut ids = BTreeMap::new();
    let weld: Vec<_> = mesh
        .pos
        .iter()
        .map(|p| {
            let key = p.map(|v| (v as f64 * 100_000.).round() as i64);
            let next = ids.len();
            *ids.entry(key).or_insert(next)
        })
        .collect();
    let mut copies: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut faces = vec![None; mesh.tris.len()];
    for (i, &t) in mesh.tris.iter().enumerate() {
        let [a, b, c] = t.map(|v| mesh.pos[v as usize]);
        let n = geom::tri_normal(a, b, c);
        if geom::dot(n, n) < 0.5 {
            continue;
        }
        let ws = t.map(|v| weld[v as usize]);
        if ws[0] == ws[1] || ws[1] == ws[2] || ws[2] == ws[0] {
            continue;
        }
        let mut key = ws;
        key.sort_unstable();
        copies.entry(key).or_default().push(i);
        faces[i] = Some((ws, n));
    }
    let mut result = Winding::default();
    let mut paired = vec![false; faces.len()];
    let mut duplicate = vec![false; faces.len()];
    for group in copies.values().filter(|g| g.len() > 1) {
        let first = faces[group[0]].unwrap().1;
        let mut same = 0;
        for &i in group {
            if geom::dot(first, faces[i].unwrap().1) > 0. {
                same += 1;
            }
        }
        let opposite = group.len() - same;
        if same == opposite {
            // FF9 exports often draw each sheet with an explicit face for each side.
            for &i in group {
                paired[i] = true;
            }
        } else if opposite == 0 {
            // Matching corners and the same orientation can be a flipped explicit back face.
            for &i in group {
                duplicate[i] = true;
            }
        }
    }
    let backs = if double_sided {
        normals.map(|ns| offset_back_faces(mesh, ns, &faces))
    } else {
        None
    };
    let mut edges: BTreeMap<(usize, usize), Vec<(usize, bool)>> = BTreeMap::new();
    for (i, face) in faces.iter().enumerate() {
        if paired[i] || duplicate[i] {
            continue;
        }
        if let Some(([a, b, c], _)) = face {
            for (&x, &y) in [(a, b), (b, c), (c, a)] {
                edges
                    .entry((x.min(y), x.max(y)))
                    .or_default()
                    .push((i, x < y));
            }
        }
    }
    let mut votes = vec![(0, 0); faces.len()];
    for edge in edges.values() {
        if let [(a, x), (b, y)] = edge.as_slice() {
            for &i in [a, b] {
                votes[i].0 += 1;
                votes[i].1 += usize::from(x == y);
            }
        }
    }
    for (i, face) in faces.into_iter().enumerate() {
        if !keep.get(i).copied().unwrap_or(false) {
            continue;
        }
        let Some((_, n)) = face else {
            continue;
        };
        if paired[i] {
            result.paired += 1;
            continue;
        }
        result.checked += 1;
        let normal_dot = normals.and_then(|all| {
            let mut m = [0.; 3];
            let points = mesh.tris[i].iter().map(|&v| all.get(v as usize));
            for authored in points {
                m = geom::add(m, authored?.map(|x| x as f32));
            }
            (geom::len(m) > 0.2).then(|| geom::dot(geom::norm(m), n))
        });
        let (edges, wrong) = votes[i];
        let back = backs.as_ref().is_some_and(|b| b[i]);
        result.offset_back += usize::from(back);
        let note = match (normal_dot, wrong, duplicate[i]) {
            (Some(dot), _, _) if dot < -0.35 && !back => Some((
                format!("face normal opposes authored normals (dot {dot:.2})"),
                f64::from((-dot).max(0.5)) * 3.,
            )),
            (_, w, _) if w >= 2 => Some((
                format!(
                    "{w} of {edges} manifold edges wind in the same direction as their neighbors"
                ),
                w as f64,
            )),
            (_, _, true) => Some(("coincident faces wind the same way".to_owned(), 1.)),
            (_, 1, _) if edges == 1 && normal_dot.is_none() => Some((
                "same winding at the only shared edge; either adjacent face may be reversed"
                    .to_owned(),
                1.,
            )),
            _ => None,
        };
        if let Some((note, strength)) = note {
            result.bad.push((i, note, strength));
        }
    }
    result
}

pub fn winding(
    model: &Model,
    tex: &[Option<Texture>],
    keep: &Keep,
    topo: &Topo,
) -> (Load, Vec<Defect>) {
    let normals = crate::fbx::gltf_normals(model);
    let mut load = Load::default();
    let mut defects = Vec::new();
    let double_sided = model
        .glb
        .list("meshes")
        .iter()
        .flat_map(|m| m["primitives"].as_array().into_iter().flatten())
        .map(|p| {
            p["material"]
                .as_u64()
                .and_then(|i| model.glb.list("materials").get(i as usize))
                .and_then(|mat| mat["doubleSided"].as_bool())
                .unwrap_or(false)
        });
    let (mut checked, mut paired, mut offset) = (0, 0, 0);
    for (mi, (mesh, double_sided)) in model.meshes.iter().zip(double_sided).enumerate() {
        let w = winding_for(mesh, normals[mi].as_deref(), &keep[mi], double_sided);
        checked += w.checked;
        paired += w.paired;
        offset += w.offset_back;
        for (i, note, raw) in w.bad {
            let tris = mesh.tris[i];
            let mut d = Defect {
                kind: Kind::Winding,
                raw,
                score: raw,
                note: format!("{} face {i}: {note}", mesh.name),
                tris: vec![(mi, i)],
                anchors: tris.map(|v| (mi, v)).to_vec(),
                boxes: Vec::new(),
                island: Some((mi, topo.island[mi][i])),
                screen: None,
            };
            if let (Some(t), Some(img)) = (mesh_tex(model, tex, mi), mesh.image) {
                for v in tris {
                    let [u, v] = mesh.uv[v as usize];
                    let (x, y) = ((u * t.w as f32) as i64, (v * t.h as f32) as i64);
                    push_box(&mut d.boxes, img, x, y, x, y, 3, t.w, t.h);
                }
            }
            defects.push(d);
        }
    }
    load.measured = checked as f64;
    load.flagged = defects.len() as f64;
    load.percent = 100. * load.flagged / load.measured.max(1.);
    load.extra
        .push(("intentional_back_faces_skipped".into(), paired as f64));
    load.extra
        .push(("offset_back_faces_checked_by_edges".into(), offset as f64));
    (load, defects)
}

const TILE: usize = 16;
type Waves = [[(f32, f32); TILE]; 13];

/// Peak strength and angle for two separate families of strokes in one screen tile.
/// Band-limit to wavelengths of about 3–8 px and use a Hann window to suppress tile borders.
fn two_axes(luma: &[f32; TILE * TILE]) -> Option<(f64, f64)> {
    static WAVES: OnceLock<Waves> = OnceLock::new();
    static WINDOW: OnceLock<[f32; TILE]> = OnceLock::new();
    let window = WINDOW.get_or_init(|| {
        std::array::from_fn(|i| {
            (1. - (i as f32 * std::f32::consts::TAU / (TILE - 1) as f32).cos()) * 0.5
        })
    });
    let waves = WAVES.get_or_init(|| {
        std::array::from_fn(|i| {
            std::array::from_fn(|x| {
                let a = (i as f32 - 6.) * x as f32 * std::f32::consts::TAU / TILE as f32;
                (a.cos(), a.sin())
            })
        })
    });
    let mean = luma.iter().sum::<f32>() / luma.len() as f32;
    let mut x_axis = [[(0.0, 0.0); TILE]; 7];
    for k in 0..=6 {
        for y in 0..TILE {
            let mut v = (0., 0.);
            for x in 0..TILE {
                let signal = (luma[y * TILE + x] - mean) * window[x] * window[y];
                let (a, b) = waves[k + 6][x];
                v.0 += signal * a;
                v.1 += signal * b;
            }
            x_axis[k][y] = v;
        }
    }
    let mut bands = Vec::new();
    for kx in 0i32..=6 {
        for ky in -6i32..=6 {
            let r = kx * kx + ky * ky;
            if !(4..=36).contains(&r) || (kx == 0 && ky <= 0) {
                continue;
            }
            let mut z: (f32, f32) = (0., 0.);
            for y in 0..TILE {
                let (a, b) = x_axis[kx as usize][y];
                let (c, d) = waves[(ky + 6) as usize][y];
                z.0 += a * c - b * d;
                z.1 += a * d + b * c;
            }
            bands.push((
                (z.0 * z.0 + z.1 * z.1) as f64,
                (ky as f64).atan2(kx as f64),
                kx,
                ky,
            ));
        }
    }
    bands.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    let &(first, a, _, _) = bands.first()?;
    // Weighted FFT amplitude (roughly sRGB levels). Flat or very low-contrast tiles do not vote.
    if first < 70.0f64.powi(2) {
        return None;
    }
    let sep = |b: f64| (a - b).cos().abs().clamp(0., 1.).acos().to_degrees();
    let &(second, b, _, _) = bands.iter().skip(1).find(|&&(v, b, x, y)| {
        sep(b) >= 45.
            && !bands
                .iter()
                .any(|&(other, _, u, w)| (u - x).abs() + (w - y).abs() == 1 && other > v)
    })?;
    let total = bands.iter().map(|b| b.0).sum::<f64>();
    if second < 60.0f64.powi(2) || first + second < total * 0.26 {
        return None;
    }
    Some((second / first, sep(b)))
}

pub fn direction_conflicts(
    model: &Model,
    tex: &[Option<Texture>],
    sc: &ShotCtx,
    keep: &[bool],
) -> SharpOut {
    let mut result = SharpOut::default();
    let px = sc.px;
    let (w, h) = (px / TILE, px / TILE);
    let mask = sc.mask(keep);
    let mut measured = vec![None; w * h];
    let mut on = vec![false; w * h];
    for gy in 0..h {
        for gx in 0..w {
            let xy = |i: usize| (gy * TILE + i / TILE) * px + gx * TILE + i % TILE;
            // Every tap must land on hair. A silhouette edge or eyebrow outside the mask can
            // produce strong Fourier peaks even on an otherwise blank card.
            if !(0..TILE * TILE).all(|i| mask[xy(i)]) {
                continue;
            }
            result.measured += 1;
            let luma = std::array::from_fn(|i| {
                let [r, g, b] = sc.shot.rgb.px[xy(i)];
                255. * (0.2126 * r + 0.7152 * g + 0.0722 * b)
            });
            let i = gy * w + gx;
            measured[i] = two_axes(&luma);
            on[i] = measured[i].is_some_and(|(ratio, _)| ratio >= CONFLICT_LIMIT);
        }
    }
    for group in grid_groups(w, h, &on, false) {
        let (raw, angle) = group
            .iter()
            .filter_map(|&i| measured[i])
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        if group.len() < 2 && raw < 0.68 {
            continue;
        }
        result.flagged_tiles += group.len();
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        let mut pixels = Vec::new();
        for &i in &group {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
            pixels.extend(tile_pixels(sc, TILE, x, y));
        }
        let mut d = Defect {
            kind: Kind::DirectionConflict,
            raw,
            score: raw / CONFLICT_LIMIT,
            note: format!(
                "two screen-space strand axes {angle:.0}° apart in {} adjacent tile(s)",
                group.len()
            ),
            tris: Vec::new(),
            anchors: Vec::new(),
            boxes: Vec::new(),
            island: None,
            screen: Some(Screen {
                view: sc.name.clone(),
                px: sc.px,
                bbox: [x0, y0, x1, y1].map(|v| (v * TILE) as i32),
            }),
        };
        attach_pixels(&mut d, model, tex, sc, &pixels);
        result.defects.push(d);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Mesh;

    #[test]
    fn reports_reversed_triangle_but_skips_intentional_opposite_faces() {
        let mesh = Mesh {
            name: "hair".into(),
            pos: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
            uv: vec![],
            joints: vec![],
            weights: vec![],
            image: None,
            tris: vec![[0, 1, 2], [0, 2, 1], [1, 2, 3]],
        };
        let w = winding_for(&mesh, Some(&[[0., 0., 1.]; 4]), &[true; 3], true);
        assert_eq!(w.paired, 2);
        assert_eq!(w.bad.iter().map(|x| x.0).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn offset_card_back_with_the_front_normals_is_intentional() {
        let mesh = Mesh {
            name: "hair".into(),
            pos: vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [0., 1., 0.],
                [0., 0., -0.02],
                [1., 0., -0.02],
                [0., 1., -0.02],
            ],
            uv: [[0., 0.], [1., 0.], [0., 1.]].repeat(2),
            joints: vec![],
            weights: vec![],
            image: None,
            tris: vec![[0, 1, 2], [3, 5, 4]],
        };
        let w = winding_for(&mesh, Some(&[[0., 0., 1.]; 6]), &[true; 2], true);
        assert_eq!(w.offset_back, 1);
        assert!(w.bad.is_empty());
    }

    #[test]
    fn recognizes_two_overlaid_stroke_directions() {
        let stripes = |mix| {
            std::array::from_fn(|i| {
                let (x, y) = ((i % TILE) as f32, (i / TILE) as f32);
                150. + 11. * (x * std::f32::consts::FRAC_PI_2).sin()
                    + mix * (y * std::f32::consts::FRAC_PI_2).sin()
            })
        };
        let pure = two_axes(&stripes(0.));
        assert!(pure.is_none_or(|(r, _)| r < CONFLICT_LIMIT), "{pure:?}");
        let (ratio, degrees) = two_axes(&stripes(10.)).unwrap();
        assert!(ratio > 0.6 && degrees > 80., "{ratio} {degrees}");
    }
}
