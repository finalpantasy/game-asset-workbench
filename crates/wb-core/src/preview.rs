//! Posed geometry for interactive and exported previews.
use crate::{
    anim::{mat_mul, read_clip, read_skin, skin_positions, transform, Clip, Mat4},
    morph::{MorphChannel, Morphs, Point},
    render::Camera,
    scene::{index, SceneInstances, GPU_INSTANCING},
    Model,
};
use std::{collections::HashMap, ops::Range, sync::Arc};

pub struct PosedPrimitive {
    pub mesh: usize,
    pose: Placement,
}

enum Placement {
    Vertices(Vec<[f32; 3]>),
    Transform(Mat4, Option<Arc<[Point]>>),
}

impl PosedPrimitive {
    pub fn positions<'a>(&'a self, source: &'a [[f32; 3]]) -> impl Iterator<Item = [f32; 3]> + 'a {
        let (positions, matrix) = match &self.pose {
            Placement::Vertices(vertices) => (vertices.as_slice(), None),
            Placement::Transform(matrix, points) => {
                (points.as_deref().unwrap_or(source), Some(matrix))
            }
        };
        positions
            .iter()
            .map(move |&point| matrix.map_or(point, |matrix| transform(matrix, point)))
    }
}

pub struct Preview<'a> {
    model: &'a Model,
    clip: Option<usize>,
    scene: Option<(ScenePreview, Option<SceneClip>)>,
}

pub struct ScenePreview {
    scene: SceneInstances,
    instances: Vec<(usize, usize)>,
    morphs: Option<Morphs>,
    bindings: Vec<Option<usize>>,
    skins: HashMap<usize, (Vec<usize>, Vec<Mat4>)>,
}

pub struct SceneClip {
    transform: Clip,
    weights: Vec<MorphChannel>,
}

impl SceneClip {
    pub fn duration(&self) -> f32 {
        self.transform.duration
    }
}

impl<'a> Preview<'a> {
    pub fn new(model: &'a Model, clip: Option<usize>) -> Result<Self, String> {
        let scene = match ScenePreview::from_model(model)? {
            Some(scene) => {
                let animation = clip.map(|i| scene.read_clip(model, i)).transpose()?;
                Some((scene, animation))
            }
            None if model.rig.is_none() && clip.is_some() => {
                return Err("rigid clip preview needs a mesh attached to a node".into());
            }
            None => None,
        };
        Ok(Self { model, clip, scene })
    }

    pub fn uses_scene(&self) -> bool {
        self.scene.is_some()
    }

    pub fn duration(&self) -> f32 {
        if let Some((_, clip)) = &self.scene {
            clip.as_ref().map_or(0.0, SceneClip::duration)
        } else {
            self.clip.map_or(0.0, |clip| self.model.clip_duration(clip))
        }
    }

    pub fn camera(&self) -> Result<Camera, String> {
        match &self.scene {
            None => Ok(Camera::frame(self.model)),
            Some((scene, _)) => {
                let (lo, hi) = scene.rest_bounds(self.model)?;
                Ok(Camera::fit_bounds(lo, hi, 1.0, 0.8, false))
            }
        }
    }

    pub fn pose(&self, time: f32) -> Result<Vec<PosedPrimitive>, String> {
        match &self.scene {
            Some((scene, clip)) => scene.pose(self.model, clip.as_ref(), time),
            None => Ok(model_pose(self.model, self.clip, time)),
        }
    }
}

pub fn model_pose(model: &Model, clip: Option<usize>, time: f32) -> Vec<PosedPrimitive> {
    model
        .posed(clip, time)
        .into_iter()
        .enumerate()
        .map(|(mesh, positions)| PosedPrimitive {
            mesh,
            pose: Placement::Vertices(positions),
        })
        .collect()
}

impl ScenePreview {
    pub fn from_model(model: &Model) -> Result<Option<Self>, String> {
        let glb = &model.glb;
        let nodes = glb.list("nodes");
        let morphs = Morphs::read(model)?;
        if model.rig.is_some() && morphs.is_none() {
            if nodes
                .iter()
                .any(|node| node["extensions"].get(GPU_INSTANCING).is_some())
                && SceneInstances::read(glb)?
                    .instances
                    .iter()
                    .any(|instance| instance.slot.is_some())
            {
                return Err("GPU instancing preview requires a rigid GLB".into());
            }
            return Ok(None);
        }
        if glb.json.get("scenes").is_none() && !nodes.iter().any(|node| node.get("mesh").is_some())
        {
            return Ok(None);
        }
        let scene = SceneInstances::read(glb)?;
        let mut start = 0;
        let meshes: Vec<Range<usize>> = glb
            .list("meshes")
            .iter()
            .map(|mesh| {
                let end = start + mesh["primitives"].as_array().map_or(0, Vec::len);
                let range = start..end;
                start = end;
                range
            })
            .collect();
        let instances: Vec<_> = scene
            .instances
            .iter()
            .enumerate()
            .flat_map(|(index, instance)| {
                meshes[instance.mesh]
                    .clone()
                    .map(move |primitive| (index, primitive))
            })
            .collect();
        if instances.is_empty() {
            return Err("the active scene has no mesh primitives".into());
        }
        let mut bindings = vec![None; nodes.len()];
        let mut skins = HashMap::new();
        for instance in &scene.instances {
            if let Some(skin) = nodes[instance.node].get("skin") {
                if instance.slot.is_some() {
                    return Err("GPU instancing preview requires a rigid mesh node".into());
                }
                let id = index(skin).ok_or("invalid scene skin index")?;
                let skin = glb
                    .list("skins")
                    .get(id)
                    .ok_or("scene skin index outside skins table")?;
                if let std::collections::hash_map::Entry::Vacant(entry) = skins.entry(id) {
                    entry.insert(read_skin(glb, skin)?);
                }
                bindings[instance.node] = Some(id);
            }
        }
        Ok(Some(Self {
            scene,
            instances,
            morphs,
            bindings,
            skins,
        }))
    }

    pub fn read_clip(&self, model: &Model, i: usize) -> Result<SceneClip, String> {
        let glb = &model.glb;
        let a = glb.list("animations").get(i).ok_or("invalid clip index")?;
        let channels = a["channels"]
            .as_array()
            .filter(|list| !list.is_empty())
            .ok_or("animation needs at least one channel")?;
        let count = glb.list("nodes").len();
        let mut weights = Vec::new();
        for channel in channels {
            let target = &channel["target"];
            let path = target["path"].as_str().unwrap_or("(missing)");
            if path == "weights" {
                let weight = MorphChannel::read(model, a, channel, self.morphs.as_ref())
                    .map_err(|error| format!("clip {i}: {error}"))?;
                if weights
                    .iter()
                    .any(|ch: &MorphChannel| ch.node == weight.node)
                {
                    return Err(format!(
                        "clip {i} has multiple weight channels for node {}",
                        weight.node
                    ));
                }
                weights.push(weight);
                continue;
            }
            if !matches!(path, "translation" | "rotation" | "scale") {
                return Err(format!("clip {i} animates {path}; preview supports translation, rotation, scale and morph weights"));
            }
            if index(&target["node"]).is_none_or(|node| node >= count) {
                return Err(format!("clip {i} refers to an invalid target node"));
            }
        }
        let mut transform = read_clip(glb, i, a)?;
        for weight in &weights {
            transform.duration = transform.duration.max(weight.duration());
        }
        Ok(SceneClip { transform, weights })
    }

    pub fn rest_bounds(&self, model: &Model) -> Result<([f32; 3], [f32; 3]), String> {
        let rest = self.pose(model, None, 0.0)?;
        bounds(model, &rest)?.ok_or_else(|| "the active scene has no vertices".into())
    }

    pub fn pose(
        &self,
        model: &Model,
        clip: Option<&SceneClip>,
        time: f32,
    ) -> Result<Vec<PosedPrimitive>, String> {
        if !time.is_finite() {
            return Err("preview time must be finite".into());
        }
        let world = self.scene.world(clip.map(|c| &c.transform), time);
        let mut animated = HashMap::new();
        if let Some(clip) = clip {
            let duration = clip.duration();
            let time = if duration > 0.0 {
                time.rem_euclid(duration)
            } else {
                0.0
            };
            for channel in &clip.weights {
                let weights = channel.sample(time);
                if weights.iter().any(|weight| !weight.is_finite()) {
                    return Err(format!(
                        "node {} has a nonfinite sampled morph weight",
                        channel.node
                    ));
                }
                animated.insert(channel.node, weights);
            }
        }
        let joints: HashMap<_, Vec<_>> = self
            .skins
            .iter()
            .map(|(&skin, (nodes, matrices))| {
                (
                    skin,
                    nodes
                        .iter()
                        .zip(matrices)
                        .map(|(&node, inv)| mat_mul(&world[node], inv))
                        .collect(),
                )
            })
            .collect();
        let mut morph_cache: HashMap<(usize, usize), Option<Arc<[Point]>>> = HashMap::new();
        let mut pose = Vec::with_capacity(self.instances.len());
        for &(id, mesh) in &self.instances {
            let instance = &self.scene.instances[id];
            let primitive = &model.meshes[mesh];
            let points = if let Some(morphs) = &self.morphs {
                match morph_cache.entry((instance.node, mesh)) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.get().clone(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let weights = animated.get(&instance.node).map(Vec::as_slice);
                        let points =
                            morphs.positions(instance.node, mesh, &primitive.pos, weights)?;
                        entry.insert(points.map(Arc::from)).clone()
                    }
                }
            } else {
                None
            };
            let placement = if let Some(skin) = self.bindings[instance.node] {
                let positions = points.as_deref().unwrap_or(&primitive.pos).iter().copied();
                Placement::Vertices(skin_positions(primitive, &joints[&skin], positions))
            } else {
                let matrix = instance.world(&world);
                if matrix.iter().any(|x| !x.is_finite()) {
                    return Err(format!(
                        "scene node {} has a nonfinite instance transform",
                        instance.node
                    ));
                }
                Placement::Transform(matrix, points)
            };
            pose.push(PosedPrimitive {
                mesh,
                pose: placement,
            });
        }
        Ok(pose)
    }
}

pub fn bounds(
    model: &Model,
    pose: &[PosedPrimitive],
) -> Result<Option<([f32; 3], [f32; 3])>, String> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for primitive in pose {
        for p in primitive.positions(&model.meshes[primitive.mesh].pos) {
            if p.iter().any(|v| !v.is_finite()) {
                return Err("preview has a nonfinite posed vertex".into());
            }
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    Ok(lo[0].is_finite().then_some((lo, hi)))
}
