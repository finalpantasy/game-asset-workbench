//! Lab palette support and directional repair for guarded paint projection.
use super::{Img, Masks};
use crate::{
    defects::lab,
    geom,
    hair::{self, FlowOpts, HairSet, Root, Select, Sheet},
    Model,
};
use std::collections::{BTreeMap, HashMap};

struct Hull {
    planes: Vec<(geom::V3, f32)>,
}

impl Hull {
    fn new(points: &[geom::V3]) -> Option<Self> {
        let first = *points.first()?;
        // Keep a small geometric epsilon so a one-color or line-shaped palette has a 3D hull.
        let eps = 0.001;
        let mut reduced = vec![
            geom::add(first, [eps, eps, eps]),
            geom::add(first, [eps, -eps, -eps]),
            geom::add(first, [-eps, eps, -eps]),
            geom::add(first, [-eps, -eps, eps]),
        ];
        // Keep the real colors that support the palette in several directions. The convex hull
        // of these samples is an inner approximation of the stock gamut plus the epsilon above.
        for x in -2..=2 {
            for y in -2..=2 {
                for z in -2..=2 {
                    if x == 0 && y == 0 && z == 0 {
                        continue;
                    }
                    let normal = [x as f32, y as f32, z as f32];
                    let p = *points
                        .iter()
                        .max_by(|&&p, &&q| geom::dot(p, normal).total_cmp(&geom::dot(q, normal)))
                        .unwrap();
                    if !reduced.contains(&p) {
                        reduced.push(p);
                    }
                }
            }
        }
        let plane = |mut t: [usize; 3]| {
            let [a, b, c] = t.map(|i| reduced[i]);
            let mut normal = geom::tri_normal(a, b, c);
            if geom::dot(normal, geom::sub(first, a)) > 0. {
                normal = geom::scale(normal, -1.);
                t.swap(1, 2);
            }
            ((normal, geom::dot(normal, a)), t)
        };
        let mut faces = [[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]]
            .map(plane)
            .to_vec();
        for i in 4..reduced.len() {
            let mut horizon = BTreeMap::new();
            faces.retain(|&((n, d), [a, b, c])| {
                let visible = geom::dot(n, reduced[i]) > d + 0.0001;
                if visible {
                    for (x, y) in [(a, b), (b, c), (c, a)] {
                        let key = (x.min(y), x.max(y));
                        if horizon.remove(&key).is_none() {
                            horizon.insert(key, (x, y));
                        }
                    }
                }
                !visible
            });
            faces.extend(
                horizon
                    .into_values()
                    .map(|(a, b)| plane([a, b, i]))
                    .filter(|((n, _), _)| geom::dot(*n, *n) > 0.5),
            );
        }
        Some(Hull {
            planes: faces.into_iter().map(|(p, _)| p).collect(),
        })
    }

    fn accepts(&self, rgb: &[u8], tol: f32) -> bool {
        let color = lab([rgb[0] as f32, rgb[1] as f32, rgb[2] as f32]);
        self.planes
            .iter()
            .all(|&(n, d)| geom::dot(n, color) <= d + tol)
    }
}

pub(super) struct Palette {
    hull: Hull,
    classified: HashMap<u32, bool>,
}

impl Palette {
    pub fn accepts(&mut self, rgb: &[u8], tolerance: f32) -> bool {
        let key = u32::from_le_bytes([rgb[0], rgb[1], rgb[2], 0]);
        *self
            .classified
            .entry(key)
            .or_insert_with(|| self.hull.accepts(rgb, tolerance))
    }
}

/// A material sheet can be shared by multiple target meshes. Give each one its own allowed
/// colors, restricted to the requested triangle and texel masks and excluding cutout fringes.
pub(super) fn palettes(
    atlas: &Img,
    loc: &[(usize, usize)],
    owner: &[u32],
    perm: &[bool],
    meshes: usize,
) -> Vec<Option<Palette>> {
    let mut colors = vec![Vec::new(); meshes];
    let stride = (owner.len() / 36000).max(1) | 1;
    for i in (0..owner.len()).step_by(stride) {
        if !perm[i] || owner[i] == 0 || atlas.rgba[i * 4 + 3] < 128 {
            continue;
        }
        let p = &atlas.rgba[4 * i..];
        colors[loc[owner[i] as usize - 1].0].push(lab([p[0] as f32, p[1] as f32, p[2] as f32]));
    }
    // Tiny masks can fall between sample sites. Keep a real allowed color for each such mesh.
    let mut missing: Vec<_> = colors.iter().map(Vec::is_empty).collect();
    if missing.iter().any(|&x| x) {
        for (i, &g) in owner.iter().enumerate() {
            if !perm[i] || g == 0 || atlas.rgba[i * 4 + 3] < 128 {
                continue;
            }
            let mi = loc[g as usize - 1].0;
            if missing[mi] {
                let p = &atlas.rgba[i * 4..];
                colors[mi].push(lab([p[0] as f32, p[1] as f32, p[2] as f32]));
                missing[mi] = false;
            }
        }
    }
    colors
        .iter()
        .map(|c| {
            Hull::new(c).map(|hull| Palette {
                hull,
                classified: HashMap::new(),
            })
        })
        .collect()
}

/// Alpha-weighted bilinear sample. Check each contributing source paint tap before mixing,
/// otherwise even a rejected color could tint a normalized sample at the paint boundary.
pub fn sample(
    paint: &Img,
    x: f32,
    y: f32,
    mut allow: impl FnMut(&[u8]) -> bool,
) -> ([f32; 4], bool) {
    let (u, v) = (x - 0.5, y - 0.5);
    let (tx, ty) = (u - u.floor(), v - v.floor());
    let (x, y) = (u.floor() as isize, v.floor() as isize);
    let mut c = [0.; 4];
    let mut rejected = false;
    for (ix, iy, wt) in [
        (0, 0, (1. - tx) * (1. - ty)),
        (1, 0, tx * (1. - ty)),
        (0, 1, (1. - tx) * ty),
        (1, 1, tx * ty),
    ] {
        let (u, v) = (
            (x + ix).clamp(0, paint.w as isize - 1) as usize,
            (y + iy).clamp(0, paint.h as isize - 1) as usize,
        );
        let p = &paint.rgba[(v * paint.w + u) * 4..][..4];
        if wt <= 1e-5 || p[3] == 0 {
            continue;
        }
        if !allow(p) {
            rejected = true;
            continue;
        }
        let a = wt * p[3] as f32;
        for k in 0..3 {
            c[k] += a * p[k] as f32;
        }
        c[3] += a;
    }
    if c[3] > 0. {
        let a = c[3];
        for v in &mut c[..3] {
            *v /= a;
        }
    }
    (c, rejected)
}

fn project_flow(
    pos: [hair::V3; 3],
    uv: [[f64; 2]; 3],
    dir: hair::V3,
    size: [usize; 2],
) -> [f32; 2] {
    let (u, v) = (hair::sub(pos[1], pos[0]), hair::sub(pos[2], pos[0]));
    let (a, b, c) = (hair::dot(u, u), hair::dot(u, v), hair::dot(v, v));
    let det = a * c - b * b;
    if det <= 1e-20 {
        return [0.; 2];
    }
    let (x, y) = (hair::dot(dir, u), hair::dot(dir, v));
    let (k, l) = ((c * x - b * y) / det, (a * y - b * x) / det);
    let p: [f32; 2] = std::array::from_fn(|i| {
        ((k * (uv[1][i] - uv[0][i]) + l * (uv[2][i] - uv[0][i])) * size[i] as f64) as f32
    });
    let n = p[0].hypot(p[1]);
    if n > 1e-8 {
        [p[0] / n, p[1] / n]
    } else {
        [0.; 2]
    }
}

pub(super) fn directions(model: &Model, masks: &Masks, image: usize, atlas: &Img) -> Vec<[f32; 2]> {
    let mut out = vec![[0.; 2]; model.triangle_count()];
    let mut start = 0;
    let mut mesh_index = 0;
    for raw in model.glb.list("meshes") {
        for _ in raw["primitives"].as_array().into_iter().flatten() {
            let m = &model.meshes[mesh_index];
            let end = start + m.tris.len();
            let selected = &masks.tri_allowed[start..end];
            if m.image == Some(image) && selected.iter().any(|&x| x) {
                if raw["extras"]["gaw_strand_uv"].as_str() == Some("v") {
                    out[start..end].fill([0., 1.]);
                } else if let Ok(hs) =
                    HairSet::build(model, mesh_index, &Select::Mask(selected.to_vec()))
                {
                    let sheet = Sheet {
                        w: atlas.w,
                        h: atlas.h,
                        rgba: &atlas.rgba,
                    };
                    let root = Root::auto(&hs);
                    let flow = hair::flow(
                        model,
                        &hs,
                        &sheet,
                        &FlowOpts {
                            root,
                            paint_weight: 0.75,
                            smooth_iters: 40,
                            part_angle: 65.,
                        },
                    );
                    for (i, &t) in hs.tris.iter().enumerate() {
                        out[start + t] = project_flow(
                            hs.corners(i),
                            hair::tri_uv(model, &hs, i),
                            flow.dir[i],
                            [atlas.w, atlas.h],
                        );
                    }
                }
            }
            start = end;
            mesh_index += 1;
        }
    }
    out
}

pub(super) struct Refill<'a> {
    pub size: [usize; 2],
    pub owner: &'a [u32],
    pub island: &'a [u32],
    pub allowed: &'a [bool],
    pub direction: &'a [[f32; 2]],
    pub strength: &'a [f32],
    pub pure: &'a [u8],
}

impl Refill<'_> {
    pub fn at(&self, start: usize) -> Option<[u8; 3]> {
        let [w, h] = self.size;
        let tri = |i: usize| (self.owner[i] as usize).checked_sub(1);
        let island = self.island[tri(start)?];
        let reach = ((w.min(h) as f32 * 0.04) as usize).clamp(8, 144);
        let origin = [(start % w) as f32 + 0.5, (start / w) as f32 + 0.5];
        let walk = |sign: f32| -> Option<(usize, usize)> {
            let mut p = origin;
            let mut prev = self.direction[tri(start)?].map(|d| d * sign);
            let mut at = start;
            for step in 1..=reach {
                let mut d = self.direction[tri(at)?];
                if d[0] * d[0] + d[1] * d[1] < 0.1 {
                    return None;
                }
                if (d[0] * prev[0] + d[1] * prev[1]) < 0. {
                    d = d.map(|v| -v);
                }
                p[0] += d[0];
                p[1] += d[1];
                if p[0] < 0. || p[0] >= w as f32 || p[1] < 0. || p[1] >= h as f32 {
                    return None;
                }
                at = p[1] as usize * w + p[0] as usize;
                if !self.allowed[at] || self.island[tri(at)?] != island {
                    return None;
                }
                if self.strength[at] > 0. {
                    return Some((at, step));
                }
                prev = d;
            }
            None
        };
        match (walk(1.), walk(-1.)) {
            (Some((a, da)), Some((b, db))) => Some(std::array::from_fn(|k| {
                let (x, y) = (self.pure[4 * a + k] as usize, self.pure[4 * b + k] as usize);
                ((x * db + y * da + (da + db) / 2) / (da + db)) as u8
            })),
            (Some((i, _)), None) | (None, Some((i, _))) => {
                Some(self.pure[4 * i..][..3].try_into().unwrap())
            }
            _ => None,
        }
    }
}

pub(super) fn across_seam(
    model: &Model,
    loc: &[(usize, usize)],
    tris: [usize; 2],
    direction: &[[f32; 2]],
    size: [usize; 2],
) -> bool {
    let to_world = |g: usize| -> Option<hair::V3> {
        let (mi, ti) = loc[g];
        let m = &model.meshes[mi];
        let t = m.tris[ti];
        let p = t.map(|v| m.pos[v as usize].map(f64::from));
        let uv = t.map(|v| m.uv[v as usize].map(f64::from));
        let d = std::array::from_fn(|k| direction[g][k] as f64 / size[k] as f64);
        hair::uv_dir_to_3d(p, uv, d).map(hair::unit)
    };
    let [Some(a), Some(b)] = tris.map(to_world) else {
        return false;
    };
    hair::dot(a, b).abs() >= 0.72
}

/// Equalize the paint change on nearby copies of the same physical edge. Keeping the stock
/// color offset protects lighting and material boundaries already present in the reference.
pub(super) struct StrandSeams<'a> {
    pub refill: Refill<'a>,
    pub stock: &'a Img,
    pub baked: &'a [u8],
    pub radius: usize,
    pub deltas: BTreeMap<usize, [f32; 4]>,
}

impl StrandSeams<'_> {
    pub fn add_pair(&mut self, points: [[f32; 2]; 2], inward: [[f32; 2]; 2], tris: [usize; 2]) {
        let [w, h] = self.refill.size;
        let index = |p: [f32; 2]| {
            (p[0] >= 0. && p[0] < w as f32 && p[1] >= 0. && p[1] < h as f32)
                .then(|| p[1] as usize * w + p[0] as usize)
        };
        let [Some(a), Some(b)] = points.map(index) else {
            return;
        };
        let anchors = [a, b];
        let mut tangent = tris.map(|g| self.refill.direction[g]);
        for i in 0..2 {
            let s = tangent[i][0] * inward[i][0] + tangent[i][1] * inward[i][1];
            if s.abs() < 0.27 {
                return;
            }
            tangent[i] = tangent[i].map(|v| v * s.signum());
        }
        if anchors.iter().any(|&i| self.stock.rgba[4 * i + 3] < 128) {
            return;
        }
        let old_lab =
            anchors.map(|i| lab(std::array::from_fn(|k| self.stock.rgba[4 * i + k] as f32)));
        if crate::defects::de(old_lab[0], old_lab[1]) > 14.0 {
            return;
        }
        let edit = |i: usize, k| self.baked[4 * i + k] as f32 - self.stock.rgba[4 * i + k] as f32;
        let diff: [f32; 3] =
            std::array::from_fn(|k| ((edit(a, k) - edit(b, k)) * 0.5).clamp(-24., 24.));
        if diff.iter().all(|v| v.abs() < 0.5) {
            return;
        }

        for k in 0..2 {
            let p = points[k];
            let here = self.refill.island[tris[k]];
            let mut prev = None;
            let sign = if k == 0 { -1. } else { 1. };
            for hop in 0..self.radius {
                let Some(i) = index([
                    p[0] + tangent[k][0] * hop as f32,
                    p[1] + tangent[k][1] * hop as f32,
                ]) else {
                    break;
                };
                let g = self.refill.owner[i];
                if g == 0
                    || !self.refill.allowed[i]
                    || self.refill.island[g as usize - 1] != here
                    || self.stock.rgba[4 * i + 3] < 128
                {
                    break;
                }
                if prev == Some(i) {
                    continue;
                }
                prev = Some(i);
                let weight = super::smooth01(1. - hop as f32 / self.radius as f32);
                let d = self.deltas.entry(i).or_default();
                for c in 0..3 {
                    d[c] += sign * diff[c] * weight;
                }
                d[3] += weight;
            }
        }
    }

    pub fn apply(self, out: &mut [u8], mut allow: impl FnMut(usize, &[u8]) -> bool) -> usize {
        let mut count = 0;
        for (i, d) in self.deltas {
            let row = &mut out[4 * i..][..3];
            let color: [u8; 3] = std::array::from_fn(|k| {
                (row[k] as f32 + d[k] / d[3].max(1.))
                    .round()
                    .clamp(0., 255.) as u8
            });
            if color != row && allow(i, &color) {
                row.copy_from_slice(&color);
                count += 1;
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hull_and_sampling_reject_spill_independently_of_alpha() {
        let red = [120, 71, 29, 255];
        let cyan = [28, 190, 184, 255];
        let h = Hull::new(&[lab([120., 71., 29.]), lab([125., 75., 30.])]).unwrap();
        assert!(h.accepts(&red, 3.));
        assert!(!h.accepts(&cyan, 3.));
        let paint = Img {
            w: 2,
            h: 1,
            rgba: [red, cyan].concat(),
        };
        let (color, rejected) = sample(&paint, 1., 0.5, |t| h.accepts(t, 3.));
        assert_eq!(color, [120., 71., 29., 127.5]);
        assert!(rejected);
    }

    #[test]
    fn seams_feather_along_flow_and_stop_at_a_locked_texel() {
        let stock = Img::new(4, 3, [92, 72, 30, 255]);
        let mut baked = stock.rgba.clone();
        baked[4..7].copy_from_slice(&[116, 96, 54]);
        let owner = [1, 1, 2, 2, 1, 1, 2, 2, 1, 1, 2, 2];
        let mut permitted = [true; 12];
        permitted[5] = false;
        let refill = Refill {
            size: [4, 3],
            owner: &owner,
            island: &[0, 1],
            allowed: &permitted,
            direction: &[[0., 1.], [0., 1.]],
            strength: &[1.; 12],
            pure: &baked,
        };
        let mut pass = StrandSeams {
            refill,
            stock: &stock,
            baked: &baked,
            radius: 3,
            deltas: Default::default(),
        };
        pass.add_pair([[1.5, 0.5], [2.5, 0.5]], [[0., 1.]; 2], [0, 1]);
        let mut out = baked.clone();
        assert_eq!(pass.apply(&mut out, |_, _| true), 4);
        assert_eq!(&out[4..7], &out[8..11]);
        assert_eq!(&out[20..24], &baked[20..24]);
        assert_eq!(&out[36..40], &baked[36..40]);
        assert!(out.chunks_exact(4).all(|p| p[3] == 255));
    }

    #[test]
    fn refill_follows_strand_and_stops_at_protected_texels() {
        let color = [153, 31, 85, 255];
        let mut rgba = vec![0; 36];
        rgba[..4].copy_from_slice(&color);
        rgba[4 * 7..4 * 8].copy_from_slice(&[0, 255, 0, 255]);
        let mut strength = [0.; 9];
        strength[0] = 1.;
        strength[7] = 1.;
        let mut allowed = [true; 9];
        allowed[3] = false;
        let refill = Refill {
            size: [3, 3],
            owner: &[1; 9],
            island: &[0],
            allowed: &allowed,
            direction: &[[1., 0.]],
            strength: &strength,
            pure: &rgba,
        };
        assert_eq!(refill.at(1), Some([153, 31, 85]));
        assert_eq!(refill.at(4), None);
    }
}
