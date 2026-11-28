//! Skeleton, clips and skinning, read from the GLB (glTF 2.0 rules).
use crate::glb::Glb;
use crate::model::Mesh;
use serde_json::Value;

pub type Mat4 = [f32; 16]; // column-major

pub fn mat_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = [0.0; 16];
    for c in 0..4 {
        for row in 0..4 {
            r[c * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum();
        }
    }
    r
}

pub fn from_trs(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> Mat4 {
    let [x, y, z, w] = q;
    let (xx, yy, zz, xy, xz, yz, wx, wy, wz) = (x * x, y * y, z * z, x * y, x * z, y * z, w * x, w * y, w * z);
    [
        (1.0 - 2.0 * (yy + zz)) * s[0], 2.0 * (xy + wz) * s[0], 2.0 * (xz - wy) * s[0], 0.0,
        2.0 * (xy - wz) * s[1], (1.0 - 2.0 * (xx + zz)) * s[1], 2.0 * (yz + wx) * s[1], 0.0,
        2.0 * (xz + wy) * s[2], 2.0 * (yz - wx) * s[2], (1.0 - 2.0 * (xx + yy)) * s[2], 0.0,
        t[0], t[1], t[2], 1.0,
    ]
}

pub(crate) fn transform(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

#[derive(Clone)]
struct Node {
    parent: Option<usize>,
    t: [f32; 3],
    r: [f32; 4],
    s: [f32; 3],
    matrix: Option<Mat4>,
}

#[derive(Clone, Copy, PartialEq)]
enum PathKind {
    T,
    R,
    S,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Interp {
    Step,
    Linear,
    Cubic,
}

struct Channel {
    node: usize,
    path: PathKind,
    interp: Interp,
    times: Vec<f32>,
    values: Vec<[f32; 4]>,
}

pub struct Clip {
    pub name: String,
    pub duration: f32,
    channels: Vec<Channel>,
}

pub struct Rig {
    nodes: Vec<Node>,
    /// Nodes ordered so every parent comes before its children.
    order: Vec<usize>,
    pub joints: Vec<usize>,
    ibm: Vec<Mat4>,
    pub clips: Vec<Clip>,
}

fn transform_array<const N: usize>(node: &Value, field: &str, default: [f32; N]) -> Result<[f32; N], String> {
    let Some(value) = node.get(field) else { return Ok(default) };
    let invalid = || format!("{field} needs {N} finite numbers");
    let values = value.as_array().filter(|a| a.len() == N).ok_or_else(invalid)?;
    let mut result = default;
    for (item, value) in result.iter_mut().zip(values) {
        *item = value.as_f64().map(|x| x as f32).filter(|x| x.is_finite()).ok_or_else(invalid)?;
    }
    Ok(result)
}

pub(crate) fn read_skin(glb: &Glb, skin: &Value) -> Result<(Vec<usize>, Vec<Mat4>), String> {
    let nodes = glb.list("nodes").len();
    let list = skin["joints"].as_array().filter(|joints| !joints.is_empty()).ok_or("skin needs at least one joint")?;
    let mut seen = std::collections::HashSet::new();
    let joints = list.iter().enumerate().map(|(slot, node)| {
        let index = node.as_u64().and_then(|n| usize::try_from(n).ok())
            .filter(|&i| i < nodes).ok_or_else(|| format!("joint slot {slot} refers to an invalid node"))?;
        if !seen.insert(index) { return Err(format!("joint node {index} appears more than once")); }
        Ok(index)
    }).collect::<Result<Vec<_>, String>>()?;
    let Some(id) = skin.get("inverseBindMatrices") else {
        let identity = vec![IDENTITY; joints.len()];
        return Ok((joints, identity));
    };
    let id = id.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or("invalid inverseBindMatrices index")?;
    let spec = glb.list("accessors").get(id).ok_or_else(|| format!("inverse bind accessor {id} is missing"))?;
    if spec["type"] != "MAT4" || spec["componentType"] != 5126 {
        return Err("inverse bind matrices need a FLOAT MAT4 accessor".into());
    }
    let data = glb.accessor(id)?;
    if data.count < joints.len() {
        return Err(format!("inverse bind accessor has {} matrices for {} joints", data.count, joints.len()));
    }
    let matrices: Vec<Mat4> = data.data.chunks_exact(16).take(joints.len())
        .map(|row| std::array::from_fn(|i| row[i] as f32)).collect();
    if matrices.iter().flatten().any(|x| !x.is_finite()) {
        return Err("inverse bind matrices contain nonfinite values".into());
    }
    Ok((joints, matrices))
}

pub(crate) struct NodeGraph {
    nodes: Vec<Node>,
    order: Vec<usize>,
}

impl NodeGraph {
    pub(crate) fn read(glb: &Glb) -> Result<Self, String> {
        let records = match glb.json.get("nodes") {
            Some(Value::Array(nodes)) => nodes.as_slice(),
            Some(_) => return Err("nodes must be an array".into()),
            None => &[],
        };
        let read = |n: &Value| -> Result<Node, String> {
            if !n.is_object() { return Err("expected an object".into()); }
            let matrix = n.get("matrix").map(|_| transform_array(n, "matrix", IDENTITY)).transpose()?;
            Ok(Node {
                parent: None,
                t: transform_array(n, "translation", [0.0; 3])?,
                r: transform_array(n, "rotation", [0.0, 0.0, 0.0, 1.0])?,
                s: transform_array(n, "scale", [1.0; 3])?,
                matrix,
            })
        };
        let mut nodes: Vec<Node> = records.iter().enumerate().map(|(i, n)| {
            read(n).map_err(|error| format!("node {i}: {error}"))
        }).collect::<Result<_, _>>()?;
        for (i, n) in records.iter().enumerate() {
            let Some(children) = n.get("children") else { continue };
            let children = children.as_array().ok_or_else(|| format!("node {i}: children must be an array"))?;
            for value in children {
                let child = value.as_u64().and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n < nodes.len()).ok_or_else(|| format!("node {i} refers to an invalid child node"))?;
                if nodes[child].parent.replace(i).is_some() {
                    return Err(format!("node {child} is listed more than once as a child"));
                }
            }
        }
        let mut order = Vec::with_capacity(nodes.len());
        let mut placed = vec![false; nodes.len()];
        while order.len() < nodes.len() {
            let before = order.len();
            for i in 0..nodes.len() {
                if !placed[i] && nodes[i].parent.map_or(true, |p| placed[p]) {
                    placed[i] = true;
                    order.push(i);
                }
            }
            if order.len() == before {
                return Err("node hierarchy has a cycle".into());
            }
        }
        Ok(Self { nodes, order })
    }

    pub(crate) fn world(&self, clip: Option<&Clip>, time: f32) -> Vec<Mat4> {
        pose_world(&self.nodes, &self.order, clip, time)
    }

    pub(crate) fn active(&self, roots: Option<&[Value]>) -> Result<Vec<usize>, String> {
        let Some(roots) = roots else { return Ok(self.order.clone()); };
        let mut active = vec![false; self.nodes.len()];
        for root in roots {
            let i = root.as_u64().and_then(|i| usize::try_from(i).ok())
                .filter(|&i| i < active.len()).ok_or("scene has an invalid root node")?;
            if self.nodes[i].parent.is_some() {
                return Err(format!("scene node {i} has a parent"));
            }
            active[i] = true;
        }
        for &i in &self.order {
            if let Some(parent) = self.nodes[i].parent {
                active[i] = active[parent];
            }
        }
        Ok(self.order.iter().copied().filter(|&i| active[i]).collect())
    }
}

pub(crate) fn read_clip(glb: &Glb, ai: usize, a: &Value) -> Result<Clip, String> {
    let samplers = a.get("samplers").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut channels = Vec::new();
    let mut duration = 0f32;
    for ch in a.get("channels").and_then(Value::as_array).into_iter().flatten() {
        let target = &ch["target"];
        let (Some(node), Some(path)) = (target["node"].as_u64(), target["path"].as_str()) else { continue };
        let path = match path {
            "translation" => PathKind::T,
            "rotation" => PathKind::R,
            "scale" => PathKind::S,
            _ => continue, // Morph-weight channels are decoded by the scene preview.
        };
        let s = samplers.get(ch["sampler"].as_u64().unwrap_or(0) as usize).ok_or("channel points to a missing sampler")?;
        let interp = match s.get("interpolation").and_then(Value::as_str).unwrap_or("LINEAR") {
            "STEP" => Interp::Step,
            "CUBICSPLINE" => Interp::Cubic,
            _ => Interp::Linear,
        };
        let input = glb.accessor(s["input"].as_u64().ok_or("sampler without input")? as usize)?;
        let output = glb.accessor(s["output"].as_u64().ok_or("sampler without output")? as usize)?;
        let times: Vec<f32> = (0..input.count).map(|i| input.get(i, 0) as f32).collect();
        let blocks = if interp == Interp::Cubic { 3 } else { 1 };
        let components = if path == PathKind::R { 4 } else { 3 };
        if input.ncomp != 1 || times.is_empty() || times[0] < 0.0 ||
            times.iter().any(|t| !t.is_finite()) || times.windows(2).any(|w| w[1] <= w[0]) ||
            times.len().checked_mul(blocks) != Some(output.count) || output.ncomp != components ||
            output.data.iter().any(|v| !v.is_finite()) {
            return Err(format!("animation {ai}, node {node}: invalid times or values for sampler"));
        }
        let values = (0..output.count).map(|i| std::array::from_fn(|k| if k < output.ncomp { output.get(i, k) as f32 } else { 0.0 })).collect();
        duration = duration.max(times.last().copied().unwrap_or(0.0));
        channels.push(Channel { node: node as usize, path, interp, times, values });
    }
    let name = a.get("name").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("clip{ai}"));
    Ok(Clip { name, duration, channels })
}

fn pose_world(nodes: &[Node], order: &[usize], clip: Option<&Clip>, t: f32) -> Vec<Mat4> {
    let mut local: Vec<Node> = nodes.to_vec();
    if let Some(c) = clip {
        let t = if c.duration > 0.0 { t.rem_euclid(c.duration) } else { 0.0 };
        for ch in &c.channels {
            let v = sample(ch, t);
            if let Some(n) = local.get_mut(ch.node) {
                n.matrix = None;
                match ch.path {
                    PathKind::T => n.t = [v[0], v[1], v[2]],
                    PathKind::R => n.r = v,
                    PathKind::S => n.s = [v[0], v[1], v[2]],
                }
            }
        }
    }
    let mut world = vec![IDENTITY; local.len()];
    for &i in order {
        let n = &local[i];
        let m = n.matrix.unwrap_or_else(|| from_trs(n.t, n.r, n.s));
        world[i] = match n.parent {
            Some(p) => mat_mul(&world[p], &m),
            None => m,
        };
    }
    world
}

impl Rig {
    pub fn from_glb(glb: &Glb) -> Result<Option<Rig>, String> {
        let Some(skin) = glb.list("skins").first() else { return Ok(None) };
        let NodeGraph { nodes, order } = NodeGraph::read(glb)?;
        let (joints, ibm) = read_skin(glb, skin)?;
        let clips = glb.list("animations").iter().enumerate()
            .map(|(i, a)| read_clip(glb, i, a)).collect::<Result<Vec<_>, _>>()?;
        Ok(Some(Rig { nodes, order, joints, ibm, clips }))
    }

    /// Joint matrices (world * inverse bind) for a clip at time `t` seconds, or the rest pose.
    pub fn joint_matrices(&self, clip: Option<usize>, t: f32) -> Vec<Mat4> {
        let clip = clip.and_then(|i| self.clips.get(i));
        let world = pose_world(&self.nodes, &self.order, clip, t);
        self.joints.iter().enumerate().map(|(k, &j)| mat_mul(&world[j], &self.ibm[k])).collect()
    }
}

fn sample(ch: &Channel, t: f32) -> [f32; 4] {
    let n = ch.times.len();
    // Cubic spline output holds (in-tangent, value, out-tangent) per key.
    let val = |k: usize| if ch.interp == Interp::Cubic { ch.values[k * 3 + 1] } else { ch.values[k] };
    if n == 0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    if t <= ch.times[0] || n == 1 {
        return val(0);
    }
    if t >= ch.times[n - 1] {
        return val(n - 1);
    }
    let k = ch.times.partition_point(|&x| x <= t) - 1;
    let (a, b) = (val(k), val(k + 1));
    if ch.interp == Interp::Step {
        return a;
    }
    let dt = ch.times[k + 1] - ch.times[k];
    let f = (t - ch.times[k]) / dt;
    if ch.interp == Interp::Cubic {
        let f2 = f * f;
        let f3 = f2 * f;
        let outgoing = ch.values[3 * k + 2];
        let incoming = ch.values[3 * (k + 1)];
        let mut v: [f32; 4] = std::array::from_fn(|j| {
            (2.0 * f3 - 3.0 * f2 + 1.0) * a[j] + (f3 - 2.0 * f2 + f) * dt * outgoing[j]
                + (3.0 * f2 - 2.0 * f3) * b[j] + (f3 - f2) * dt * incoming[j]
        });
        if ch.path == PathKind::R {
            let len = v.iter().map(|x| x*x).sum::<f32>().sqrt();
            if len == 0.0 { return a; }
            v.iter_mut().for_each(|x| *x /= len);
        }
        return v;
    }
    if ch.path == PathKind::R {
        let d: f32 = (0..4).map(|i| a[i] * b[i]).sum();
        let sgn = if d < 0.0 { -1.0 } else { 1.0 };
        let mut q: [f32; 4] = std::array::from_fn(|i| a[i] * (1.0 - f) + b[i] * f * sgn);
        let l = q.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
        q.iter_mut().for_each(|x| *x /= l);
        q
    } else {
        std::array::from_fn(|i| a[i] * (1.0 - f) + b[i] * f)
    }
}

#[cfg(test)]
mod sampling_tests {
    use super::*;

    #[test]
    fn cubic_pose_uses_segment_tangents_and_elapsed_seconds() {
        let mut ch = Channel {
            node: 0, path: PathKind::T, interp: Interp::Cubic, times: vec![1.0, 3.0],
            values: vec![[99.0; 4], [0.0; 4], [4.0; 4], [2.0; 4], [0.0; 4], [99.0; 4]],
        };
        assert_eq!(sample(&ch, 2.0), [0.5; 4]);
        assert_eq!(sample(&ch, 0.0), [0.0; 4]);
        assert_eq!(sample(&ch, 4.0), [0.0; 4]);
        ch.path = PathKind::R;
        ch.values[1] = [0., 0., 0., 1.];
        ch.values[4] = ch.values[1];
        ch.values[2] = [0., 4., 0., 0.];
        ch.values[3] = [0.; 4];
        let q = sample(&ch, 2.0);
        assert!((q[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert_eq!(q[1], q[3]);
    }
}

impl Rig {
    /// Per joint, in the bind pose (object space): the joint's head and the direction its bone runs
    /// (toward the mean head of its child joints, else away from its parent joint, else +Y).
    pub fn bind_bones(&self) -> Vec<([f64; 3], [f64; 3])> {
        let n = self.joints.len();
        let world: Vec<Option<Mat4>> = (0..n).map(|k| invert_affine(&self.ibm[k])).collect();
        let head: Vec<[f64; 3]> = world.iter().map(|w| w.map(|m| [m[12] as f64, m[13] as f64, m[14] as f64]).unwrap_or([0.0; 3])).collect();
        let joint_of_node: std::collections::HashMap<usize, usize> = self.joints.iter().enumerate().map(|(k, &j)| (j, k)).collect();
        let parent: Vec<Option<usize>> = (0..n)
            .map(|k| {
                let mut at = self.nodes[self.joints[k]].parent;
                while let Some(p) = at {
                    if let Some(&pk) = joint_of_node.get(&p) {
                        return Some(pk);
                    }
                    at = self.nodes[p].parent;
                }
                None
            })
            .collect();
        (0..n)
            .map(|k| {
                let kids: Vec<usize> = (0..n).filter(|&c| parent[c] == Some(k)).collect();
                let unit = |v: [f64; 3]| {
                    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    if l > 1e-9 { Some([v[0] / l, v[1] / l, v[2] / l]) } else { None }
                };
                let toward = if kids.is_empty() {
                    None
                } else {
                    let m = kids.iter().fold([0.0; 3], |a, &c| [a[0] + head[c][0], a[1] + head[c][1], a[2] + head[c][2]]);
                    let m = [m[0] / kids.len() as f64, m[1] / kids.len() as f64, m[2] / kids.len() as f64];
                    unit([m[0] - head[k][0], m[1] - head[k][1], m[2] - head[k][2]])
                };
                let away = parent[k].and_then(|p| unit([head[k][0] - head[p][0], head[k][1] - head[p][1], head[k][2] - head[p][2]]));
                (head[k], toward.or(away).unwrap_or([0.0, 1.0, 0.0]))
            })
            .collect()
    }
}

/// Inverse of an affine column-major matrix (None when its 3x3 part is singular).
fn invert_affine(m: &Mat4) -> Option<Mat4> {
    let a = [[m[0] as f64, m[4] as f64, m[8] as f64], [m[1] as f64, m[5] as f64, m[9] as f64], [m[2] as f64, m[6] as f64, m[10] as f64]];
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if det.abs() < 1e-18 {
        return None;
    }
    let i = [
        [(a[1][1] * a[2][2] - a[1][2] * a[2][1]) / det, (a[0][2] * a[2][1] - a[0][1] * a[2][2]) / det, (a[0][1] * a[1][2] - a[0][2] * a[1][1]) / det],
        [(a[1][2] * a[2][0] - a[1][0] * a[2][2]) / det, (a[0][0] * a[2][2] - a[0][2] * a[2][0]) / det, (a[0][2] * a[1][0] - a[0][0] * a[1][2]) / det],
        [(a[1][0] * a[2][1] - a[1][1] * a[2][0]) / det, (a[0][1] * a[2][0] - a[0][0] * a[2][1]) / det, (a[0][0] * a[1][1] - a[0][1] * a[1][0]) / det],
    ];
    let t = [m[12] as f64, m[13] as f64, m[14] as f64];
    let it = [
        -(i[0][0] * t[0] + i[0][1] * t[1] + i[0][2] * t[2]),
        -(i[1][0] * t[0] + i[1][1] * t[1] + i[1][2] * t[2]),
        -(i[2][0] * t[0] + i[2][1] * t[1] + i[2][2] * t[2]),
    ];
    Some([
        i[0][0] as f32, i[1][0] as f32, i[2][0] as f32, 0.0,
        i[0][1] as f32, i[1][1] as f32, i[2][1] as f32, 0.0,
        i[0][2] as f32, i[1][2] as f32, i[2][2] as f32, 0.0,
        it[0] as f32, it[1] as f32, it[2] as f32, 1.0,
    ])
}

/// Linear blend skinning of one mesh's vertices.
pub fn skin(mesh: &Mesh, joints: &[Mat4]) -> Vec<[f32; 3]> {
    skin_positions(mesh, joints, mesh.pos.iter().copied())
}

pub(crate) fn skin_positions(mesh: &Mesh, joints: &[Mat4], positions: impl Iterator<Item = [f32; 3]>) -> Vec<[f32; 3]> {
    positions.enumerate()
        .map(|(v, p)| {
            let mut out = [0.0f32; 3];
            let mut wsum = 0.0;
            for c in 0..4 {
                let w = mesh.weights[v][c];
                if w <= 0.0 {
                    continue;
                }
                let Some(m) = joints.get(mesh.joints[v][c] as usize) else { continue };
                let q = transform(m, p);
                for k in 0..3 {
                    out[k] += w * q[k];
                }
                wsum += w;
            }
            if wsum > 0.0 {
                out.map(|x| x / wsum)
            } else {
                p
            }
        })
        .collect()
}

/// Local translation, rotation (quaternion x, y, z, w) and scale of one joint node.
pub type Local = ([f32; 3], [f32; 4], [f32; 3]);

impl Rig {
    /// Local transform of every joint node for a clip at `t` seconds (None = the rest pose), in joint
    /// order. Joint nodes that carry a `matrix` instead of translation, rotation and scale read as
    /// identity unless a clip animates them.
    pub fn joint_locals(&self, clip: Option<usize>, t: f32) -> Vec<Local> {
        let mut local: Vec<Node> = self.nodes.clone();
        if let Some(c) = clip.and_then(|c| self.clips.get(c)) {
            let t = if c.duration > 0.0 { t.rem_euclid(c.duration) } else { 0.0 };
            for ch in &c.channels {
                let v = sample(ch, t);
                if let Some(n) = local.get_mut(ch.node) {
                    match ch.path {
                        PathKind::T => n.t = [v[0], v[1], v[2]],
                        PathKind::R => n.r = v,
                        PathKind::S => n.s = [v[0], v[1], v[2]],
                    }
                }
            }
        }
        self.joints.iter().map(|&j| (local[j].t, local[j].r, local[j].s)).collect()
    }

    /// Joint matrices (world * inverse bind) when the joint nodes take the given local transforms
    /// (one per joint, as `joint_locals` returns them, possibly from another model with the same
    /// skeleton). Nodes that are not joints keep their rest transform.
    pub fn joint_matrices_with(&self, locals: &[Local]) -> Vec<Mat4> {
        let mut local: Vec<Node> = self.nodes.clone();
        for (k, &j) in self.joints.iter().enumerate() {
            if let (Some(l), Some(n)) = (locals.get(k), local.get_mut(j)) {
                n.matrix = None;
                n.t = l.0;
                n.r = l.1;
                n.s = l.2;
            }
        }
        let mut world = vec![IDENTITY; local.len()];
        for &i in &self.order {
            let n = &local[i];
            let m = n.matrix.unwrap_or_else(|| from_trs(n.t, n.r, n.s));
            world[i] = match n.parent {
                Some(p) => mat_mul(&world[p], &m),
                None => m,
            };
        }
        self.joints.iter().enumerate().map(|(k, &j)| mat_mul(&world[j], &self.ibm[k])).collect()
    }

    /// World matrix of every joint node at rest (the bind pose), in joint order.
    pub fn rest_joint_world(&self) -> Vec<Mat4> {
        let world = self.rest_world();
        self.joints.iter().map(|&j| world[j]).collect()
    }

    pub(crate) fn rest_world(&self) -> Vec<Mat4> {
        let mut world = vec![IDENTITY; self.nodes.len()];
        for &i in &self.order {
            let n = &self.nodes[i];
            let m = n.matrix.unwrap_or_else(|| from_trs(n.t, n.r, n.s));
            world[i] = match n.parent {
                Some(p) => mat_mul(&world[p], &m),
                None => m,
            };
        }
        world
    }

    /// Inverse bind matrices, in joint order.
    pub fn inverse_binds(&self) -> &[Mat4] {
        &self.ibm
    }

    /// For each joint, the index (in joint order) of its nearest ancestor that is also a joint.
    pub fn joint_parents(&self) -> Vec<Option<usize>> {
        self.parents_of_joints(&self.joints)
    }

    pub(crate) fn parents_of_joints(&self, joints: &[usize]) -> Vec<Option<usize>> {
        let joint_of_node: std::collections::HashMap<usize, usize> = joints.iter().enumerate().map(|(k, &j)| (j, k)).collect();
        joints.iter()
            .map(|&j| {
                let mut at = self.nodes[j].parent;
                while let Some(p) = at {
                    if let Some(&pk) = joint_of_node.get(&p) {
                        return Some(pk);
                    }
                    at = self.nodes[p].parent;
                }
                None
            })
            .collect()
    }
}
