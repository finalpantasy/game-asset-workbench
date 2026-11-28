//! Morph target positions and weight animation for interactive and exported previews.
use crate::{
    anim::Interp,
    clip_diff::{interpolation, key_times, key_values},
    scene::index,
    Model,
};
use serde_json::Value;

pub(crate) type Point = [f32; 3];

pub(crate) struct Morphs {
    targets: Vec<Vec<Option<Vec<Point>>>>,
    defaults: Vec<Vec<f32>>,
}

impl Morphs {
    pub(crate) fn read(model: &Model) -> Result<Option<Self>, String> {
        let glb = &model.glb;
        let meshes = glb.list("meshes");
        if !meshes.iter().any(|mesh| {
            mesh["primitives"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|p| p.get("targets").is_some()))
        }) {
            return Ok(None);
        }
        let mut targets = Vec::new();
        let mut mesh_defaults = Vec::new();
        for (mi, mesh) in meshes.iter().enumerate() {
            let mut width = None;
            for (pi, primitive) in mesh["primitives"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let entries = match primitive.get("targets") {
                    Some(Value::Array(targets)) if !targets.is_empty() => targets.as_slice(),
                    None => &[],
                    _ => {
                        return Err(format!(
                            "mesh {mi} primitive {pi} needs a nonempty morph target array"
                        ))
                    }
                };
                if width.is_some_and(|w| w != entries.len()) {
                    return Err(format!(
                        "mesh {mi} primitives have different morph target counts"
                    ));
                }
                width = Some(entries.len());
                let vertex_count = model.meshes[targets.len()].pos.len();
                let mut deltas = Vec::new();
                for target in entries {
                    let attrs = target.as_object().ok_or("morph target must be an object")?;
                    let delta = attrs
                        .get("POSITION")
                        .map(|value| {
                            let id = index(value).ok_or("invalid morph POSITION accessor index")?;
                            if glb
                                .list("accessors")
                                .get(id)
                                .is_none_or(|spec| spec["type"] != "VEC3")
                            {
                                return Err("morph POSITION needs a VEC3 accessor".to_owned());
                            }
                            let acc = glb.accessor(id)?;
                            if acc.count != vertex_count
                                || acc.ncomp != 3
                                || acc.data.iter().any(|x| !x.is_finite())
                            {
                                return Err(
                                    "morph POSITION must have one finite VEC3 delta per vertex"
                                        .to_owned(),
                                );
                            }
                            Ok(acc
                                .data
                                .chunks_exact(3)
                                .map(|v| [v[0] as f32, v[1] as f32, v[2] as f32])
                                .collect())
                        })
                        .transpose()
                        .map_err(|error| format!("mesh {mi} primitive {pi}: {error}"))?;
                    deltas.push(delta);
                }
                targets.push(deltas);
            }
            mesh_defaults.push(
                weights(mesh.get("weights"), width.unwrap_or(0))
                    .map_err(|error| format!("mesh {mi}: {error}"))?,
            );
        }
        let mut defaults = Vec::new();
        for (i, node) in glb.list("nodes").iter().enumerate() {
            let base = node
                .get("mesh")
                .and_then(index)
                .and_then(|mesh| mesh_defaults.get(mesh));
            let values = match (base, node.get("weights")) {
                (Some(base), Some(value)) => {
                    weights(Some(value), base.len()).map_err(|e| format!("node {i}: {e}"))?
                }
                (Some(base), None) => base.clone(),
                (None, Some(_)) => {
                    return Err(format!("node {i} supplies morph weights without a mesh"))
                }
                (None, None) => Vec::new(),
            };
            defaults.push(values);
        }
        Ok(Some(Self { targets, defaults }))
    }

    pub(crate) fn positions(
        &self,
        node: usize,
        primitive: usize,
        source: &[Point],
        animated: Option<&[f32]>,
    ) -> Result<Option<Vec<Point>>, String> {
        let weights = animated.unwrap_or(&self.defaults[node]);
        let deltas = &self.targets[primitive];
        if !weights
            .iter()
            .zip(deltas)
            .any(|(&weight, delta)| weight != 0.0 && delta.is_some())
        {
            return Ok(None);
        }
        let mut result = source.to_vec();
        for (&weight, delta) in weights.iter().zip(deltas) {
            if let Some(delta) = delta.as_ref().filter(|_| weight != 0.0) {
                for (p, d) in result.iter_mut().zip(delta) {
                    for axis in 0..3 {
                        p[axis] += weight * d[axis];
                    }
                }
            }
        }
        if result.iter().flatten().any(|p| !p.is_finite()) {
            return Err(format!(
                "node {node} primitive {primitive} has a nonfinite morphed vertex"
            ));
        }
        Ok(Some(result))
    }
}

fn weights(value: Option<&Value>, count: usize) -> Result<Vec<f32>, String> {
    let Some(value) = value else {
        return Ok(vec![0.0; count]);
    };
    let values = value
        .as_array()
        .filter(|v| v.len() == count)
        .ok_or_else(|| format!("expected {count} morph weights"))?;
    values
        .iter()
        .map(|v| {
            v.as_f64()
                .map(|x| x as f32)
                .filter(|v| v.is_finite())
                .ok_or_else(|| "morph weight must be finite".into())
        })
        .collect()
}

pub(crate) struct MorphChannel {
    pub(crate) node: usize,
    times: Vec<f32>,
    values: Vec<f32>,
    width: usize,
    mode: Interp,
}

impl MorphChannel {
    pub(crate) fn read(
        model: &Model,
        clip: &Value,
        channel: &Value,
        geometry: Option<&Morphs>,
    ) -> Result<Self, String> {
        let node = index(&channel["target"]["node"]).ok_or("weight channel needs a target node")?;
        let width = geometry
            .and_then(|g| g.defaults.get(node))
            .map(Vec::len)
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("node {node} has no morph targets"))?;
        let sampler = index(&channel["sampler"])
            .and_then(|i| clip["samplers"].get(i))
            .ok_or("weight channel refers to a missing sampler")?;
        let input = index(&sampler["input"]).ok_or("weight sampler needs an input accessor")?;
        let times: Vec<_> = key_times(&model.glb, input)?
            .into_iter()
            .map(|x| x as f32)
            .collect();
        let (values, blocks) = key_values(&model.glb, sampler, "weights", times.len())?;
        if values.count / (times.len() * blocks) != width {
            return Err(format!(
                "node {node} weight channel needs {width} values per key"
            ));
        }
        let mode = match interpolation(sampler)? {
            "STEP" => Interp::Step,
            "CUBICSPLINE" => Interp::Cubic,
            _ => Interp::Linear,
        };
        Ok(Self {
            node,
            times,
            values: values.data.into_iter().map(|x| x as f32).collect(),
            width,
            mode,
        })
    }

    pub(crate) fn duration(&self) -> f32 {
        *self.times.last().expect("validated timeline")
    }

    pub(crate) fn sample(&self, time: f32) -> Vec<f32> {
        let cubic = self.mode == Interp::Cubic;
        let stride = if cubic { 3 * self.width } else { self.width };
        let value_offset = if cubic { self.width } else { 0 };
        let val = |key: usize| {
            let offset = key * stride + value_offset;
            &self.values[offset..offset + self.width]
        };
        let end = self.times.len() - 1;
        if time <= self.times[0] {
            return val(0).to_vec();
        }
        if time >= self.times[end] {
            return val(end).to_vec();
        }
        let k = self.times.partition_point(|&x| x <= time) - 1;
        let a = val(k);
        if self.mode == Interp::Step {
            return a.to_vec();
        }
        let b = val(k + 1);
        let dt = self.times[k + 1] - self.times[k];
        let f = (time - self.times[k]) / dt;
        if cubic {
            let f2 = f * f;
            let f3 = f2 * f;
            let outgoing = (3 * k + 2) * self.width;
            let incoming = 3 * (k + 1) * self.width;
            (0..self.width)
                .map(|j| {
                    (2.0 * f3 - 3.0 * f2 + 1.0) * a[j]
                        + (f3 - 2.0 * f2 + f) * dt * self.values[outgoing + j]
                        + (3.0 * f2 - 2.0 * f3) * b[j]
                        + (f3 - f2) * dt * self.values[incoming + j]
                })
                .collect()
        } else {
            a.iter()
                .zip(b)
                .map(|(&a, &b)| a * (1.0 - f) + b * f)
                .collect()
        }
    }
}
