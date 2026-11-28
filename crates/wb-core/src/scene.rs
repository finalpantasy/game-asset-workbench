//! Resolve the mesh nodes of the glTF scene used for preview.
use crate::{
    anim::{from_trs, mat_mul, Clip, Mat4, NodeGraph},
    glb::{Accessor, Glb, MAX_IMPLICIT_BYTES},
};
use serde_json::Value;

pub(crate) struct SceneInstances {
    graph: NodeGraph,
    pub(crate) instances: Vec<MeshInstance>,
}

pub(crate) const GPU_INSTANCING: &str = "EXT_mesh_gpu_instancing";

pub(crate) struct MeshInstance {
    pub(crate) node: usize,
    pub(crate) mesh: usize,
    pub(crate) slot: Option<usize>,
    local: Option<Mat4>,
}

impl MeshInstance {
    pub(crate) fn world(&self, nodes: &[Mat4]) -> Mat4 {
        let parent = nodes[self.node];
        self.local.map_or(parent, |local| mat_mul(&parent, &local))
    }
}

impl SceneInstances {
    pub(crate) fn read(glb: &Glb) -> Result<Self, String> {
        let graph = NodeGraph::read(glb)?;
        let active = graph.active(scene_roots(glb)?)?;
        let nodes = glb.list("nodes");
        let mesh_count = glb.list("meshes").len();
        let mut instances = Vec::new();
        for node in active {
            let record = &nodes[node];
            let extension = record["extensions"].get(GPU_INSTANCING);
            let Some(value) = record.get("mesh") else {
                if extension.is_some() {
                    return Err(format!("node {node} uses {GPU_INSTANCING} without a mesh"));
                }
                continue;
            };
            let mesh = index(value)
                .filter(|&mesh| mesh < mesh_count)
                .ok_or_else(|| format!("scene node {node} refers to an invalid mesh"))?;
            if let Some(extension) = extension {
                let matrices = instance_matrices(glb, extension)
                    .map_err(|error| format!("node {node} {GPU_INSTANCING}: {error}"))?;
                instances.extend(matrices.into_iter().enumerate().map(|(slot, matrix)| {
                    MeshInstance {
                        node,
                        mesh,
                        slot: Some(slot),
                        local: Some(matrix),
                    }
                }));
            } else {
                instances.push(MeshInstance {
                    node,
                    mesh,
                    slot: None,
                    local: None,
                });
            }
        }
        Ok(Self { graph, instances })
    }

    pub(crate) fn world(&self, clip: Option<&Clip>, time: f32) -> Vec<Mat4> {
        self.graph.world(clip, time)
    }
}

fn instance_matrices(glb: &Glb, extension: &Value) -> Result<Vec<Mat4>, String> {
    let attrs = extension["attributes"]
        .as_object()
        .filter(|attrs| !attrs.is_empty())
        .ok_or("attributes must be a nonempty object")?;
    let mut count = None;
    let (mut translation, mut rotation, mut scale) = (None, None, None);
    for (name, value) in attrs {
        let id = index(value).ok_or_else(|| format!("{name} needs an accessor index"))?;
        let spec = glb
            .list("accessors")
            .get(id)
            .ok_or_else(|| format!("{name} accessor {id} is missing"))?;
        let rows = spec
            .get("count")
            .and_then(index)
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("{name} needs a positive accessor count"))?;
        if spec.get("bufferView").is_none()
            && rows > MAX_IMPLICIT_BYTES / std::mem::size_of::<Mat4>()
        {
            return Err("zero-based instances exceed the 256 MiB transform limit".into());
        }
        if count.is_some_and(|count| count != rows) {
            return Err(format!(
                "{name} count {rows} differs from the other instance attributes"
            ));
        }
        count = Some(rows);
        let (output, kind) = match name.as_str() {
            "TRANSLATION" => (&mut translation, "VEC3"),
            "ROTATION" => (&mut rotation, "VEC4"),
            "SCALE" => (&mut scale, "VEC3"),
            custom if custom.starts_with('_') => continue,
            _ => return Err(format!("unknown instance attribute {name}")),
        };
        let normalized = spec["normalized"].as_bool().unwrap_or(false);
        let component = spec["componentType"].as_u64();
        let valid = (component == Some(5126) && !normalized)
            || (name == "ROTATION" && matches!(component, Some(5120 | 5122)) && normalized);
        if !valid || spec["type"] != kind {
            return Err(format!("{name} needs a supported {kind} accessor"));
        }
        *output = Some(
            glb.accessor(id)
                .map_err(|error| format!("{name}: {error}"))?,
        );
    }
    if translation.is_none() && rotation.is_none() && scale.is_none() {
        // Validate the storage for custom-only batches before allocating matrices.
        let (name, accessor) = attrs.iter().next().expect("nonempty instance attributes");
        glb.accessor(index(accessor).expect("validated accessor index"))
            .map_err(|error| format!("{name}: {error}"))?;
    }
    (0..count.expect("nonempty instance attributes"))
        .map(|row| {
            let t = vector(&translation, row, [0.0; 3]);
            let mut q = vector(&rotation, row, [0.0, 0.0, 0.0, 1.0]);
            let s = vector(&scale, row, [1.0; 3]);
            let length = q.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>().sqrt();
            if !length.is_finite() || length == 0.0 || t.iter().chain(&s).any(|v| !v.is_finite()) {
                return Err(format!("instance {row} has an invalid transform"));
            }
            for v in &mut q {
                *v = (f64::from(*v) / length) as f32;
            }
            Ok(from_trs(t, q, s))
        })
        .collect()
}

fn vector<const N: usize>(accessor: &Option<Accessor>, row: usize, default: [f32; N]) -> [f32; N] {
    accessor.as_ref().map_or(default, |data| {
        std::array::from_fn(|i| data.get(row, i) as f32)
    })
}

pub(crate) fn index(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|i| usize::try_from(i).ok())
}

fn scene_roots(glb: &Glb) -> Result<Option<&[Value]>, String> {
    let Some(scenes) = glb.json.get("scenes") else {
        if glb.json.get("scene").is_some() {
            return Err("default scene has no scenes table".into());
        }
        return Ok(None);
    };
    let scenes = scenes.as_array().ok_or("scenes must be an array")?;
    let i = glb.json.get("scene").map_or(Ok(0), |value| {
        index(value).ok_or("invalid default scene index")
    })?;
    let scene = scenes
        .get(i)
        .ok_or("default scene index outside scenes table")?;
    match scene.get("nodes") {
        Some(roots) => roots
            .as_array()
            .map(|roots| Some(roots.as_slice()))
            .ok_or("scene nodes must be an array".to_owned()),
        None => Ok(Some(&[])),
    }
}
