//! What changed between two exports: texture pixels, meshes, skeleton, clips.
use crate::analysis::Parts;
use crate::model::Mesh;
use crate::{Model, Texture};
use std::collections::{HashMap, VecDeque};

pub struct TexDiff {
    pub name: String,
    pub a_index: Option<usize>,
    pub b_index: Option<usize>,
    pub a_size: Option<[usize; 2]>,
    pub b_size: Option<[usize; 2]>,
    /// Size the comparison ran at (the larger of the two).
    pub size: [usize; 2],
    /// True when one side was scaled up to compare (then nearly every pixel differs).
    pub resized: bool,
    pub changed: usize,
    pub total: usize,
    /// 1 where a pixel changed, at `size`.
    pub mask: Vec<u8>,
    /// Changed area as [x0, y0, x1, y1] (exclusive), at `size`.
    pub bbox: Option<[usize; 4]>,
    /// Changed pixels per kit part id, largest first (only for atlases the kit maps).
    pub by_part: Vec<(u8, usize)>,
}

impl TexDiff {
    pub fn label(&self) -> String {
        let index = |i: Option<usize>| i.map_or_else(|| "-".into(), |i| i.to_string());
        format!("{} [A {} / B {}]", self.name, index(self.a_index), index(self.b_index))
    }

    pub fn status(&self) -> &'static str {
        match (self.a_size, self.b_size) {
            (None, _) => "only in B",
            (_, None) => "only in A",
            _ if !self.resized && self.changed == 0 => "same",
            _ => "changed",
        }
    }
    /// Is the pixel at (u, v) changed?
    pub fn changed_at(&self, u: f32, v: f32) -> bool {
        let [w, h] = self.size;
        let x = ((u * w as f32) as i64).clamp(0, w as i64 - 1) as usize;
        let y = ((v * h as f32) as i64).clamp(0, h as i64 - 1) as usize;
        self.mask.get(y * w + x).copied().unwrap_or(0) != 0
    }
}

pub struct MeshDiff {
    pub name: String,
    pub a_source: Option<PrimitiveSource>,
    pub b_source: Option<PrimitiveSource>,
    pub geometry_triangles_a: usize,
    pub geometry_triangles_b: usize,
    pub a: Option<(usize, usize)>, // (vertices, triangles)
    pub b: Option<(usize, usize)>,
    pub moved_vertices: usize,
    pub uv_changed_vertices: usize,
    pub weights: crate::weight_diff::WeightDiff,
    pub material: crate::material_diff::MaterialDiff,
    pub triangles_same: bool,
    /// Per vertex: moved or new UV (empty when the vertex counts differ).
    pub changed_verts: Vec<bool>,
    // Filled only for a comparable mesh whose indexed triangle list changed.
    shared_faces: HashMap<[u32; 3], usize>,
}

#[derive(Clone, Copy)]
pub struct PrimitiveSource {
    pub mesh: usize,
    pub primitive: usize,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct PrimitiveKey {
    name: Option<String>,
    // Named meshes use occurrence order. Unnamed meshes use the source mesh index.
    occurrence: usize,
    primitive: usize,
}

fn primitive_sources(model: &Model) -> Vec<(PrimitiveKey, PrimitiveSource)> {
    let mut result = Vec::with_capacity(model.meshes.len());
    let mut occurrences = HashMap::new();
    for (mesh, record) in model.glb.list("meshes").iter().enumerate() {
        let name = record["name"].as_str();
        let occurrence = match name {
            Some(n) => {
                let count = occurrences.entry(n).or_insert(0);
                let current = *count;
                *count += 1;
                current
            }
            None => mesh,
        };
        let count = record["primitives"].as_array().map_or(0, Vec::len);
        for primitive in 0..count {
            let key = PrimitiveKey { name: name.map(str::to_owned), occurrence, primitive };
            result.push((key, PrimitiveSource {mesh, primitive}));
        }
    }
    result
}

fn face_key([a,b,c]: [u32;3]) -> [u32;3] {
    [a,b,c].min([b,c,a]).min([c,a,b])
}

fn face_counts(mesh: &Mesh) -> HashMap<[u32;3],usize> {
    let mut counts = HashMap::new();
    for &tri in &mesh.tris { *counts.entry(face_key(tri)).or_default() += 1; }
    counts
}

impl MeshDiff {
    pub fn location(&self) -> String {
        let format = |source: Option<PrimitiveSource>| source.map_or_else(|| "-".into(), |s| format!("{}:{}", s.mesh,s.primitive));
        format!("A {} / B {}",format(self.a_source),format(self.b_source))
    }

    fn geometry_flags<'a>(&'a self, mesh: &'a Mesh) -> impl Iterator<Item=bool> + 'a {
        let comparable = matches!((self.a,self.b), (Some((a,_)),Some((b,_))) if a == b);
        let mut seen = HashMap::<[u32;3],usize>::new();
        mesh.tris.iter().map(move |&tri| {
            if !comparable { return true; }
            if !self.triangles_same {
                let key = face_key(tri);
                let n = seen.entry(key).or_default();
                *n += 1;
                if *n > self.shared_faces.get(&key).copied().unwrap_or(0) { return true; }
            }
            tri.iter().any(|&v| self.changed_verts.get(v as usize) == Some(&true))
        })
    }

    pub fn status(&self) -> &'static str {
        match (self.a, self.b) {
            (None, _) => "only in B",
            (_, None) => "only in A",
            (Some(a), Some(b)) if a != b => "different shape",
            _ if self.moved_vertices == 0 && self.uv_changed_vertices == 0 && self.triangles_same => "same",
            _ => "changed",
        }
    }
}

pub struct ModelDiff {
    pub identical_files: bool,
    pub bytes: [usize; 2],
    pub textures: Vec<TexDiff>,
    // Rows for each exact image name, in occurrence order within that name.
    texture_rows: HashMap<String, Vec<usize>>,
    pub meshes: Vec<MeshDiff>,
    mesh_rows: HashMap<PrimitiveKey, usize>,
    pub joints_same: bool,
    pub rig: crate::rig_diff::RigDiff,
    pub scene: crate::scene_diff::SceneDiff,
    pub clips: [Vec<String>; 2],
    pub clip_diffs: Vec<crate::clip_diff::ClipDiff>,
}

impl ModelDiff {
    pub fn changed_pixels(&self) -> usize {
        self.textures.iter().map(|t| t.changed).sum()
    }
}

fn scaled(t: &Texture, w: usize, h: usize, x: usize, y: usize) -> &[u8] {
    let sx = x * t.w / w;
    let sy = y * t.h / h;
    let o = (sy * t.w + sx) * 4;
    &t.rgba[o..o + 4]
}

/// Pixel diff of two textures; `tol` is the largest per-channel change still counted as the same.
pub fn texture_diff(name: &str, a: Option<&Texture>, b: Option<&Texture>, parts: Option<&Parts>, tol: u8) -> TexDiff {
    let a_size = a.map(|t| [t.w, t.h]);
    let b_size = b.map(|t| [t.w, t.h]);
    let size = [a_size.map_or(0, |s| s[0]).max(b_size.map_or(0, |s| s[0])), a_size.map_or(0, |s| s[1]).max(b_size.map_or(0, |s| s[1]))];
    let [w, h] = size;
    let mut d = TexDiff { name: name.into(), a_index: None, b_index: None, a_size, b_size, size, resized: a_size.is_some() && b_size.is_some() && a_size != b_size, changed: 0, total: w * h, mask: vec![0; w * h], bbox: None, by_part: vec![], };
    let (Some(a), Some(b)) = (a, b) else {
        d.mask.fill(1);
        d.changed = w * h;
        d.bbox = Some([0, 0, w, h]);
        return d;
    };
    let mut bb = [usize::MAX, usize::MAX, 0, 0];
    let mut counts = [0usize; 256];
    let part_map = parts.and_then(|p| p.map_for(name));
    for y in 0..h {
        for x in 0..w {
            let (pa, pb) = (scaled(a, w, h, x, y), scaled(b, w, h, x, y));
            if (0..4).any(|c| pa[c].abs_diff(pb[c]) > tol) {
                d.mask[y * w + x] = 1;
                d.changed += 1;
                bb = [bb[0].min(x), bb[1].min(y), bb[2].max(x + 1), bb[3].max(y + 1)];
                if let Some((_, s, ids)) = part_map {
                    counts[ids[(y * s / h) * s + x * s / w] as usize] += 1;
                }
            }
        }
    }
    if d.changed > 0 {
        d.bbox = Some(bb);
    }
    d.by_part = counts.iter().enumerate().filter(|(_, &n)| n > 0).map(|(i, &n)| (i as u8, n)).collect();
    d.by_part.sort_by(|x, y| y.1.cmp(&x.1));
    d
}

/// Match exact image names, pairing repeated names in each file's image order.
fn image_pairs(a: &Model, b: &Model) -> Vec<(Option<usize>, Option<usize>)> {
    let mut available: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (i, image) in b.images.iter().enumerate() {
        available.entry(&image.name).or_default().push_back(i);
    }
    let mut pairs = Vec::new();
    let mut used = vec![false; b.images.len()];
    for (i, image) in a.images.iter().enumerate() {
        let j = available.get_mut(image.name.as_str()).and_then(VecDeque::pop_front);
        if let Some(j) = j { used[j] = true; }
        pairs.push((Some(i), j));
    }
    pairs.extend(used.iter().enumerate().filter(|(_, seen)| !**seen).map(|(j, _)| (None, Some(j))));
    pairs
}

fn compare_meshes(a: &Model, b: &Model) -> (Vec<MeshDiff>, HashMap<PrimitiveKey, usize>) {
    let a_sources = primitive_sources(a);
    let b_sources = primitive_sources(b);
    let weight_a = crate::weight_diff::Context::new(&a.glb);
    let weight_b = crate::weight_diff::Context::new(&b.glb);
    let material_a = crate::material_diff::Context::new(&a.glb);
    let material_b = crate::material_diff::Context::new(&b.glb);
    let mut remaining: HashMap<_, _> = b_sources.iter().enumerate()
        .map(|(i, (key, _))| (key, i)).collect();
    let mut pairs = Vec::new();
    for (ai, (key, _)) in a_sources.iter().enumerate() {
        pairs.push((key, Some(ai), remaining.remove(key)));
    }
    for (bi, (key, _)) in b_sources.iter().enumerate() {
        if remaining.contains_key(key) { pairs.push((key, None, Some(bi))); }
    }
    let mut rows = HashMap::new();
    let mut meshes = Vec::with_capacity(pairs.len());
    for (key, ai, bi) in pairs {
        rows.insert(key.clone(), meshes.len());
        let ma = ai.map(|i| &a.meshes[i]);
        let mb = bi.map(|i| &b.meshes[i]);
        let a_source = ai.map(|i| a_sources[i].1);
        let b_source = bi.map(|i| b_sources[i].1);
        let weights = crate::weight_diff::compare(
            [&weight_a, &weight_b],
            [a_source.zip(ma.map(|m| m.pos.len())), b_source.zip(mb.map(|m| m.pos.len()))],
        );
        let mut d = MeshDiff {
            name: ma.or(mb).expect("one side of mesh pair exists").name.clone(),
            a_source,
            b_source,
            weights,
            material: crate::material_diff::compare([&material_a, &material_b], [a_source, b_source]),
            geometry_triangles_a: 0,
            geometry_triangles_b: 0,
            a: ma.map(|m| (m.pos.len(), m.tris.len())),
            b: mb.map(|m| (m.pos.len(), m.tris.len())),
            moved_vertices: 0,
            uv_changed_vertices: 0,
            triangles_same: false,
            changed_verts: vec![],
            shared_faces: HashMap::new(),
        };
        if let (Some(x), Some(y)) = (ma, mb) {
            if x.pos.len() == y.pos.len() && x.uv.len() == y.uv.len() {
                let moved: Vec<bool> = x.pos.iter().zip(&y.pos).map(|(p, q)| (0..3).any(|k| (p[k] - q[k]).abs() > 1e-6)).collect();
                let uv: Vec<bool> = x.uv.iter().zip(&y.uv).map(|(p, q)| (0..2).any(|k| (p[k] - q[k]).abs() > 1e-7)).collect();
                d.moved_vertices = moved.iter().filter(|&&c| c).count();
                d.uv_changed_vertices = uv.iter().filter(|&&c| c).count();
                d.changed_verts = moved.iter().zip(&uv).map(|(a, b)| *a || *b).collect();
            }
            d.triangles_same = x.tris == y.tris;
            if !d.triangles_same && x.pos.len() == y.pos.len() {
                let right = face_counts(y);
                d.shared_faces = face_counts(x);
                d.shared_faces.retain(|key, n| {
                    *n = (*n).min(right.get(key).copied().unwrap_or(0));
                    *n > 0
                });
            }
        }
        if d.status() != "same" {
            d.geometry_triangles_a = ma.map_or(0, |m| d.geometry_flags(m).filter(|v| *v).count());
            d.geometry_triangles_b = mb.map_or(0, |m| d.geometry_flags(m).filter(|v| *v).count());
        }
        meshes.push(d);
    }
    (meshes, rows)
}

/// Compares two opened exports. Images and meshes retain their names in reports.
pub fn diff(a: &Model, at: &[Option<Texture>], b: &Model, bt: &[Option<Texture>], parts: Option<&Parts>, tol: u8) -> ModelDiff {
    let mut textures = Vec::new();
    let mut texture_rows: HashMap<String, Vec<usize>> = HashMap::new();
    for (ai, bi) in image_pairs(a, b) {
        let left = ai.map(|i| &a.images[i]);
        let right = bi.map(|i| &b.images[i]);
        let raw_name = &left.or(right).expect("image pair has at least one side").name;
        let name = raw_name.trim_end_matches(".png");
        let ta = ai.and_then(|i| at.get(i)).and_then(Option::as_ref);
        let tb = bi.and_then(|i| bt.get(i)).and_then(Option::as_ref);
        let mut row = if matches!((left, right), (Some(x), Some(y)) if x.bytes == y.bytes) {
            let s = ta.map(|t| [t.w, t.h]).unwrap_or([0, 0]);
            TexDiff { name: name.to_owned(), a_index: ai, b_index: bi, a_size: Some(s), b_size: Some(s), size: s, resized: false, changed: 0, total: s[0] * s[1], mask: vec![0; s[0] * s[1]], bbox: None, by_part: vec![] }
        } else {
            texture_diff(name, ta, tb, parts, tol)
        };
        row.a_index = ai;
        row.b_index = bi;
        texture_rows.entry(raw_name.clone()).or_default().push(textures.len());
        textures.push(row);
    }
    let (meshes, mesh_rows) = compare_meshes(a, b);
    ModelDiff {
        identical_files: a.glb.to_bytes() == b.glb.to_bytes(),
        bytes: [a.file_len, b.file_len],
        textures,
        texture_rows,
        meshes,
        mesh_rows,
        joints_same: a.joint_names == b.joint_names,
        rig: crate::rig_diff::compare(a, b),
        scene: crate::scene_diff::compare(&a.glb, &b.glb),
        clips: [a.clips.clone(), b.clips.clone()],
        clip_diffs: crate::clip_diff::compare(&a.glb, &b.glb),
    }
}

/// One side of a comparison, for `untouched_parts`: the model, its changed triangles and each triangle's part.
pub struct Side<'a> {
    pub model: &'a Model,
    pub changed: &'a [Vec<bool>],
    pub tri_parts: &'a [Vec<u8>],
}

/// Per texture in `d`: the kit parts on that texture that nothing touched. No changed pixel lies in the
/// part's area and no triangle of the part (on either side) moved, got a new UV, or covers a changed pixel.
/// Empty for textures that exist on one side only or that the kit does not map.
pub fn untouched_parts(d: &ModelDiff, parts: &Parts, sides: [Side; 2]) -> Vec<Vec<u8>> {
    d.textures
        .iter()
        .map(|t| {
            if t.a_size.is_none() || t.b_size.is_none() {
                return vec![];
            }
            let mut hit = [false; 256];
            for &(id, n) in &t.by_part {
                hit[id as usize] |= n > 0;
            }
            for (s, index) in sides.iter().zip([t.a_index, t.b_index]) {
                for (mi, m) in s.model.meshes.iter().enumerate() {
                    let Some(img) = m.image else { continue };
                    if Some(img) != index {
                        continue;
                    }
                    for (&c, &p) in s.changed[mi].iter().zip(&s.tri_parts[mi]) {
                        hit[p as usize] |= c;
                    }
                }
            }
            parts.ids_in(&t.name).into_iter().filter(|&id| !hit[id as usize]).collect()
        })
        .collect()
}

/// Per primitive: geometry edits, unmatched faces or changed paint sampled by the triangle.
pub fn changed_triangles(model: &Model, d: &ModelDiff) -> Vec<Vec<bool>> {
    let by_paint = paint_changed_triangles(model, d);
    model
        .meshes
        .iter()
        .zip(by_paint).zip(primitive_sources(model))
        .map(|((m, paint),(key,_))| {
            let Some(&row) = d.mesh_rows.get(&key) else { return paint };
            d.meshes[row].geometry_flags(m).zip(paint).map(|(g,p)| g || p).collect()
        })
        .collect()
}

fn paint_changed_triangles(model: &Model, d: &ModelDiff) -> Vec<Vec<bool>> {
    let mut occurrences: HashMap<&str, usize> = HashMap::new();
    let image_rows: Vec<_> = model.images.iter().map(|image| {
        let n = occurrences.entry(&image.name).or_default();
        let row = d.texture_rows.get(&image.name).and_then(|rows| rows.get(*n)).copied();
        *n += 1;
        row
    }).collect();
    model
        .meshes
        .iter()
        .map(|m| {
            let Some(td) = m.image.and_then(|i| image_rows[i]).map(|row| &d.textures[row]) else {
                return vec![false; m.tris.len()];
            };
            if td.changed == 0 {
                return vec![false; m.tris.len()];
            }
            let [w, h] = td.size;
            m.tris
                .iter()
                .map(|t| {
                    let p = t.map(|v| [m.uv[v as usize][0] * w as f32, m.uv[v as usize][1] * h as f32]);
                    let x0 = p.iter().map(|q| q[0]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
                    let x1 = (p.iter().map(|q| q[0]).fold(f32::MIN, f32::max).ceil() as usize).min(w);
                    let y0 = p.iter().map(|q| q[1]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
                    let y1 = (p.iter().map(|q| q[1]).fold(f32::MIN, f32::max).ceil() as usize).min(h);
                    let [a, b, c] = p;
                    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                    if area.abs() < 1e-9 {
                        return td.changed_at((a[0] + b[0] + c[0]) / (3.0 * w as f32), (a[1] + b[1] + c[1]) / (3.0 * h as f32));
                    }
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                            let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                            let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                            if w0 >= 0.0 && w1 >= 0.0 && w0 + w1 <= 1.0 && td.mask[y * w + x] != 0 {
                                return true;
                            }
                        }
                    }
                    false
                })
                .collect()
        })
        .collect()
}
