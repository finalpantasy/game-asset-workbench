//! Small CPU renderer: unlit textured triangles (the way the game draws characters),
//! a depth buffer, and a pick buffer that records which triangle owns each pixel.
use crate::{preview::PosedPrimitive, Model, Texture};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub target: [f32; 3],
    pub fov_y: f32,
    /// Orthographic (the game's field camera) instead of perspective.
    pub ortho: bool,
    /// Half the view height in world units, for orthographic views.
    pub ortho_half: f32,
}

/// Bounds of the model's rest pose: (low corner, high corner).
pub fn bounds(model: &Model) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for m in &model.meshes {
        for p in &m.pos {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    (lo, hi)
}

impl Camera {
    /// Front view of the whole model in a square view. glTF front of the character is -z.
    pub fn frame(model: &Model) -> Camera {
        Camera::fit(model, 1.0, 0.8, false)
    }

    /// Front view where the model's height fills `fill` of the view height and its width fits too.
    pub fn fit(model: &Model, aspect: f32, fill: f32, ortho: bool) -> Camera {
        let (lo, hi) = bounds(model);
        Self::fit_bounds(lo, hi, aspect, fill, ortho)
    }

    pub fn fit_bounds(lo: [f32; 3], hi: [f32; 3], aspect: f32, fill: f32, ortho: bool) -> Camera {
        let target = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]));
        let half_h = 0.5 * (hi[1] - lo[1]);
        // Width allows for turning the model: the larger of its x and z extents.
        let half_w = 0.5 * (hi[0] - lo[0]).max(hi[2] - lo[2]);
        let fov_y = 30f32.to_radians();
        let need = (half_h / fill).max(half_w / (aspect.max(0.1) * 0.95)).max(1e-3);
        let t = (fov_y * 0.5).tan();
        Camera { yaw: std::f32::consts::PI, pitch: 0.0, dist: need / t + half_w, target, fov_y, ortho, ortho_half: need }
    }

    /// Widen a level square perspective preview so its bounds remain visible.
    pub fn contain_bounds(&mut self, lo: [f32; 3], hi: [f32; 3]) {
        let mut fits = true;
        for x in [lo[0], hi[0]] {
            for y in [lo[1], hi[1]] {
                for z in [lo[2], hi[2]] {
                    let [u, v, depth] = self.project(100, 100, [x, y, z]);
                    fits &= depth > 1e-3 && (2.0..=98.0).contains(&u) && (2.0..=98.0).contains(&v);
                }
            }
        }
        if !fits {
            self.target = std::array::from_fn(|k| 0.5 * lo[k] + 0.5 * hi[k]);
            let [hx, hy, hz] = std::array::from_fn(|k| 0.5 * hi[k] - 0.5 * lo[k]);
            let (sin, cos) = self.yaw.sin_cos();
            let half_width = hx * cos.abs() + hz * sin.abs();
            let half_depth = hx * sin.abs() + hz * cos.abs();
            self.dist =
                half_depth + half_width.max(hy).max(1e-3) / (0.92 * (self.fov_y * 0.5).tan()) + 1e-3;
        }
    }

    /// Zoom by a factor (< 1 moves closer).
    pub fn zoom(&mut self, f: f32) {
        self.dist *= f;
        self.ortho_half *= f;
    }

    /// Screen position (x, y in pixels of a `w` by `h` frame) and camera depth of a world point,
    /// the same projection `render` uses.
    pub fn project(&self, w: usize, h: usize, p: [f32; 3]) -> [f32; 3] {
        let (eye, f, r, u) = self.basis();
        let d = sub(p, eye);
        let z = dot(d, f);
        let (cx, cy) = (0.5 * w as f32, 0.5 * h as f32);
        if self.ortho {
            let s = 0.5 * h as f32 / self.ortho_half.max(1e-6);
            [cx + s * dot(d, r), cy - s * dot(d, u), z]
        } else {
            let focal = 0.5 * h as f32 / (self.fov_y * 0.5).tan();
            [cx + focal * dot(d, r) / z, cy - focal * dot(d, u) / z, z]
        }
    }

    fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
        let (cp, sp, cy, sy) = (self.pitch.cos(), self.pitch.sin(), self.yaw.cos(), self.yaw.sin());
        let eye = [self.target[0] + self.dist * cp * sy, self.target[1] + self.dist * sp, self.target[2] + self.dist * cp * cy];
        let f = norm(sub(self.target, eye));
        let r = norm(cross(f, [0.0, 1.0, 0.0]));
        let u = cross(r, f);
        (eye, f, r, u)
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(1e-20);
    [a[0] / l, a[1] / l, a[2] / l]
}

pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
    /// Global triangle id per pixel (see `tri_offsets`), -1 for background.
    pub pick: Vec<i32>,
}

/// Optional data sampled at the same winning fragments as the color frame.
/// Each requested array is replaced by a row-major image.
#[derive(Default)]
pub struct SurfacePasses {
    pub depth: Option<Vec<f32>>,
    pub uv: Option<Vec<[f32; 2]>>,
    pub position: Option<Vec<[f32; 3]>>,
    pub instance: Option<Vec<u32>>,
}

impl Frame {
    /// Clear uncovered pixels to transparent black and return the visible x, y, width and height.
    pub fn transparent_background(&mut self) -> Option<[usize; 4]> {
        let (mut left, mut top, mut right, mut bottom) = (self.w, self.h, 0, 0);
        for (i, (id, pixel)) in self.pick.iter().zip(self.rgba.chunks_exact_mut(4)).enumerate() {
            if *id < 0 {
                pixel.fill(0);
            } else {
                let (x, y) = (i % self.w, i / self.w);
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
        (right > left).then(|| [left, top, right - left, bottom - top])
    }
}

/// Start of each mesh's triangles in the global triangle numbering.
pub fn tri_offsets(model: &Model) -> Vec<usize> {
    let mut o = Vec::with_capacity(model.meshes.len());
    let mut acc = 0;
    for m in &model.meshes {
        o.push(acc);
        acc += m.tris.len();
    }
    o
}

/// Splits a global triangle id into (mesh, triangle).
pub fn split_id(model: &Model, id: usize) -> (usize, usize) {
    let mut rest = id;
    for (mi, m) in model.meshes.iter().enumerate() {
        if rest < m.tris.len() {
            return (mi, rest);
        }
        rest -= m.tris.len();
    }
    (model.meshes.len(), 0)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    /// Mipmaps with trilinear filtering: what the game shows with the HD Characters plugin.
    Smooth,
    /// Nearest texel from the full-size texture: shows the painted pixels exactly.
    Texels,
}

pub struct Options<'a> {
    pub cam: Camera,
    pub w: usize,
    pub h: usize,
    /// Background gradient, top and bottom.
    pub background: ([u8; 3], [u8; 3]),
    pub filter: Filter,
    /// Posed vertex positions per mesh (from `Model::posed`); None = rest pose.
    pub positions: Option<&'a [Vec<[f32; 3]>]>,
}

#[derive(Clone, Copy)]
enum Wrap {
    Clamp,
    Repeat,
    Mirror,
}

impl Wrap {
    fn gltf(value: Option<u64>) -> Self {
        match value {
            Some(33071) => Self::Clamp,
            Some(33648) => Self::Mirror,
            _ => Self::Repeat,
        }
    }

    fn index(self, index: f32, size: usize) -> usize {
        let i = index.floor() as i64;
        let n = size as i64;
        let resolved = match self {
            Self::Clamp => i.clamp(0, n - 1),
            Self::Repeat => i.rem_euclid(n),
            Self::Mirror => {
                let other = i.rem_euclid(2 * n);
                other.min(2 * n - other - 1)
            }
        };
        resolved as usize
    }
}

fn shot_wrap(model: &Model) -> Vec<[Wrap; 2]> {
    let glb = &model.glb;
    glb.list("meshes").iter().flat_map(|mesh| {
        mesh["primitives"].as_array().into_iter().flatten().map(move |part| {
            let sampler = part["material"].as_u64()
                .and_then(|i| glb.list("materials").get(i as usize))
                .and_then(|m| m["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64())
                .and_then(|i| glb.list("textures").get(i as usize))
                .and_then(|t| t["sampler"].as_u64())
                .and_then(|i| glb.list("samplers").get(i as usize));
            ["wrapS", "wrapT"].map(|key| Wrap::gltf(sampler.and_then(|s| s[key].as_u64())))
        })
    }).collect()
}

fn fetch(l: (usize, usize, &[u8]), u: f32, v: f32, wrap: [Wrap; 2]) -> [f32; 4] {
    let (w, h, px) = l;
    let x = u * w as f32 - 0.5;
    let y = v * h as f32 - 0.5;
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let mut out = [0.0; 4];
    for (dx, dy, wt) in [(0.0, 0.0, (1.0 - fx) * (1.0 - fy)), (1.0, 0.0, fx * (1.0 - fy)), (0.0, 1.0, (1.0 - fx) * fy), (1.0, 1.0, fx * fy)] {
        let o = (wrap[1].index(y0 + dy, h) * w + wrap[0].index(x0 + dx, w)) * 4;
        for c in 0..4 {
            out[c] += wt * px[o + c] as f32;
        }
    }
    out
}

fn sample(t: &Texture, u: f32, v: f32, lod: f32, filter: Filter, wrap: [Wrap; 2]) -> [f32; 4] {
    match filter {
        Filter::Texels => {
            let sx = wrap[0].index(u * t.w as f32, t.w);
            let sy = wrap[1].index(v * t.h as f32, t.h);
            let o = (sy * t.w + sx) * 4;
            [t.rgba[o] as f32, t.rgba[o + 1] as f32, t.rgba[o + 2] as f32, t.rgba[o + 3] as f32]
        }
        Filter::Smooth => {
            let lod = lod.clamp(0.0, (t.levels() - 1) as f32);
            let l0 = lod.floor() as usize;
            let f = lod - l0 as f32;
            let a = fetch(t.level(l0), u, v, wrap);
            if f < 0.01 || l0 + 1 >= t.levels() {
                return a;
            }
            let b = fetch(t.level(l0 + 1), u, v, wrap);
            std::array::from_fn(|c| a[c] * (1.0 - f) + b[c] * f)
        }
    }
}

/// A tint value that greys a triangle out (darkened, colorless) instead of mixing a color in,
/// so a selection stands out whatever its own color.
pub const DIM: [u8; 3] = [0, 0, 1];

/// `textures` is indexed by image (see `crate::image_textures`).
/// `tint(mesh, tri)` returns a highlight color mixed over the texture, `DIM`, or None.
pub fn render(model: &Model, textures: &[Option<Texture>], o: &Options, tint: &dyn Fn(usize, usize) -> Option<[u8; 3]>) -> Frame {
    render_masked(model, textures, o, tint, None)
}

/// As `render`, drawing only the triangles `keep(mesh, tri)` accepts (isolating a part, or
/// hiding one to see what is behind it). Hidden triangles never reach the pick buffer.
pub fn render_preview(
    model: &Model, textures: &[Option<Texture>], o: &Options, pose: &[PosedPrimitive],
    tint: &dyn Fn(usize, usize) -> Option<[u8; 3]>,
) -> Frame {
    draw(model, textures, o, tint, None, Some(pose), None)
}

pub fn render_masked(model: &Model, textures: &[Option<Texture>], o: &Options, tint: &dyn Fn(usize, usize) -> Option<[u8; 3]>, keep: Option<&dyn Fn(usize, usize) -> bool>) -> Frame {
    draw(model, textures, o, tint, keep, None, None)
}

/// Render an unlit GLB shot and sample its visible surface on the same pixel grid.
pub fn render_passes(model: &Model, textures: &[Option<Texture>], o: &Options, pose: &[PosedPrimitive],
                     keep: &dyn Fn(usize, usize) -> bool, passes: &mut SurfacePasses) -> Frame {
    draw(model, textures, o, &|_, _| None, Some(keep), Some(pose), Some(passes))
}

fn draw(
    model: &Model, textures: &[Option<Texture>], o: &Options, tint: &dyn Fn(usize, usize) -> Option<[u8; 3]>,
    keep: Option<&dyn Fn(usize, usize) -> bool>, pose: Option<&[PosedPrimitive]>,
    mut passes: Option<&mut SurfacePasses>,
) -> Frame {
    let (w, h) = (o.w.max(1), o.h.max(1));
    let wraps = passes.is_some().then(|| shot_wrap(model));
    if let Some(p) = passes.as_deref_mut() {
        if let Some(uv) = &mut p.uv { *uv = vec![[f32::NAN; 2]; w * h]; }
        if let Some(position) = &mut p.position { *position = vec![[f32::NAN; 3]; w * h]; }
        if let Some(instance) = &mut p.instance { *instance = vec![0; w * h]; }
    }
    let mut rgba = vec![0u8; w * h * 4];
    let (top, bot) = o.background;
    for y in 0..h {
        let f = y as f32 / h as f32;
        let c: [u8; 3] = std::array::from_fn(|k| (top[k] as f32 * (1.0 - f) + bot[k] as f32 * f) as u8);
        for x in 0..w {
            rgba[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let mut pick = vec![-1i32; w * h];
    let mut izbuf = vec![f32::MIN; w * h];
    let cam = &o.cam;
    let (eye, f, r, u) = cam.basis();
    let focal = 0.5 * h as f32 / (cam.fov_y * 0.5).tan();
    let oscale = 0.5 * h as f32 / cam.ortho_half.max(1e-6);
    let (cx, cy) = (0.5 * w as f32, 0.5 * h as f32);
    let offsets = tri_offsets(model);
    for draw_index in 0..pose.map_or(model.meshes.len(), <[PosedPrimitive]>::len) {
        let instance = pose.map(|draws| &draws[draw_index]);
        let mi = instance.map_or(draw_index, |instance| instance.mesh);
        let m = &model.meshes[mi];
        let tex = m.image.and_then(|i| textures.get(i)).and_then(|t| t.as_ref());
        let wrap = wraps.as_ref().and_then(|a| a.get(mi)).copied().unwrap_or([Wrap::Clamp; 2]);
        // Project one primitive at a time, keeping shared mesh vertices in local space.
        let project = |p| {
            let d = sub(p, eye);
            let z = dot(d, f);
            if cam.ortho {
                [cx + oscale * dot(d, r), cy - oscale * dot(d, u), z]
            } else {
                [cx + focal * dot(d, r) / z, cy - focal * dot(d, u) / z, z]
            }
        };
        let proj: Vec<_> = match instance {
            Some(instance) => instance.positions(&m.pos).map(project).collect(),
            None => o.positions.and_then(|p| p.get(mi)).unwrap_or(&m.pos).iter().copied().map(project).collect(),
        };
        for (ti, t) in m.tris.iter().enumerate() {
            if keep.is_some_and(|k| !k(mi, ti)) {
                continue;
            }
            let [a, b, c] = t.map(|v| proj[v as usize]);
            if a.iter().chain(&b).chain(&c).any(|v| !v.is_finite()) {
                continue;
            }
            if (!cam.ortho || passes.is_some()) && (a[2] < 1e-3 || b[2] < 1e-3 || c[2] < 1e-3) {
                continue;
            }
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-9 {
                continue;
            }
            let x0 = (a[0].min(b[0]).min(c[0]).floor().max(0.0)) as usize;
            let x1 = (a[0].max(b[0]).max(c[0]).ceil().min(w as f32 - 1.0)).max(0.0) as usize;
            let y0 = (a[1].min(b[1]).min(c[1]).floor().max(0.0)) as usize;
            let y1 = (a[1].max(b[1]).max(c[1]).ceil().min(h as f32 - 1.0)).max(0.0) as usize;
            if x0 > x1 || y0 > y1 {
                continue;
            }
            let uv = t.map(|v| m.uv[v as usize]);
            // Depth as 1/z (perspective) or -z (orthographic): larger is nearer either way.
            let iz = if cam.ortho { [-a[2], -b[2], -c[2]] } else { [1.0 / a[2], 1.0 / b[2], 1.0 / c[2]] };
            // Mip level: texels per screen pixel over this triangle.
            let lod = tex.map_or(0.0, |tx| {
                let du1 = [(uv[1][0] - uv[0][0]) * tx.w as f32, (uv[1][1] - uv[0][1]) * tx.h as f32];
                let du2 = [(uv[2][0] - uv[0][0]) * tx.w as f32, (uv[2][1] - uv[0][1]) * tx.h as f32];
                let tex_area = (du1[0] * du2[1] - du1[1] * du2[0]).abs();
                (tex_area / area.abs()).max(1e-9).sqrt().log2().max(0.0)
            });
            let hl = tint(mi, ti);
            let gid = (offsets[mi] + ti) as i32;
            for y in y0..=y1 {
                let py = y as f32 + 0.5;
                for x in x0..=x1 {
                    let px = x as f32 + 0.5;
                    let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
                    let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let i = y * w + x;
                    let z = w0 * iz[0] + w1 * iz[1] + w2 * iz[2];
                    if z <= izbuf[i] {
                        continue;
                    }
                    let surface_uv = || {
                        std::array::from_fn(|k| if cam.ortho {
                            w0 * uv[0][k] + w1 * uv[1][k] + w2 * uv[2][k]
                        } else {
                            (w0 * uv[0][k] * iz[0] + w1 * uv[1][k] * iz[1] + w2 * uv[2][k] * iz[2]) / z
                        })
                    };
                    let coordinates = (tex.is_some() || passes.as_ref().is_some_and(|p| p.uv.is_some())).then(surface_uv);
                    let mut col = [200.0f32, 200.0, 200.0, 255.0];
                    if let (Some(tx), Some([tu, tv])) = (tex, coordinates) {
                        col = sample(tx, tu, tv, lod, o.filter, wrap);
                        if col[3] < 128.0 {
                            continue; // alpha cutout
                        }
                    }
                    if hl == Some(DIM) {
                        let g = (col[0] * 0.3 + col[1] * 0.59 + col[2] * 0.11) * 0.3 + 14.0;
                        col[0] = g;
                        col[1] = g;
                        col[2] = g + 4.0;
                    } else if let Some(hc) = hl {
                        for k in 0..3 {
                            col[k] = col[k] * 0.4 + hc[k] as f32 * 0.6;
                        }
                    }
                    izbuf[i] = z;
                    pick[i] = gid;
                    if let Some(p) = passes.as_deref_mut() {
                        if let Some(out) = &mut p.uv { out[i] = coordinates.unwrap(); }
                        if let Some(out) = &mut p.instance { out[i] = draw_index as u32 + 1; }
                        if let Some(out) = &mut p.position {
                            let (distance, scale) = if cam.ortho { (-z, oscale) } else { (z.recip(), focal * z) };
                            let (horizontal, vertical) = ((px - cx) / scale, (cy - py) / scale);
                            out[i] = std::array::from_fn(|axis| eye[axis] + f[axis] * distance + r[axis] * horizontal + u[axis] * vertical);
                        }
                    }
                    for k in 0..3 {
                        rgba[i * 4 + k] = col[k].clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    if let Some(depth) = passes.and_then(|p| p.depth.as_mut()) {
        for (value, &id) in izbuf.iter_mut().zip(&pick) {
            *value = if id < 0 { f32::INFINITY } else if cam.ortho { -*value } else { value.recip() };
        }
        *depth = izbuf;
    }
    Frame { w, h, rgba, pick }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_samples_both_sides_of_the_texel_boundary() {
        let pixels = [255, 0, 0, 255, 0, 0, 255, 255];
        let level = (2, 1, pixels.as_slice());
        assert_eq!(fetch(level, 1.25, 0.5, [Wrap::Repeat, Wrap::Clamp]), [255.0, 0.0, 0.0, 255.0]);
        assert_eq!(fetch(level, 1.25, 0.5, [Wrap::Mirror, Wrap::Clamp]), [0.0, 0.0, 255.0, 255.0]);
        assert_eq!(fetch(level, 1.0, 0.5, [Wrap::Repeat, Wrap::Clamp]), [127.5, 0.0, 127.5, 255.0]);
        assert_eq!(fetch(level, 1.0, 0.5, [Wrap::Clamp, Wrap::Clamp]), [0.0, 0.0, 255.0, 255.0]);
    }
}
