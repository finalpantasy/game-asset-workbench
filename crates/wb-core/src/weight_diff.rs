//! Compare the effective joint influences stored on a mesh primitive.
use crate::{
    clip_diff::{identities, Identity},
    diff::PrimitiveSource,
    glb::{Accessor, Glb},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const TOLERANCE: f64 = 1e-6;

pub struct WeightDiff {
    pub status: &'static str,
    pub changed_vertices: Option<usize>,
    pub first_vertex: Option<usize>,
    pub max_delta: Option<f64>,
    pub issues: Vec<String>,
}

impl WeightDiff {
    fn new(status: &'static str) -> Self {
        Self {
            status,
            changed_vertices: None,
            first_vertex: None,
            max_delta: None,
            issues: Vec::new(),
        }
    }

    pub fn changed(&self) -> bool {
        matches!(
            self.status,
            "added" | "removed" | "changed" | "different vertex counts"
        )
    }

    pub fn description(&self) -> String {
        match (self.changed_vertices, self.first_vertex) {
            (Some(count), Some(first)) => {
                let vertex = if count == 1 { "vertex" } else { "vertices" };
                format!("{count} {vertex} changed (first vertex {first})")
            }
            _ => self.status.to_owned(),
        }
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Joint<'a> {
    Bound(Identity<'a>),
    Slot(usize),
}

struct Weights<'a> {
    palette: Option<Vec<Identity<'a>>>,
    sets: Vec<(Accessor, Accessor)>,
    vertices: usize,
}

impl<'a> Weights<'a> {
    fn influences(&self, vertex: usize, result: &mut BTreeMap<Joint<'a>, f64>) {
        result.clear();
        for (joints, weights) in &self.sets {
            for lane in 0..4 {
                let weight = weights.get(vertex, lane);
                if weight == 0.0 {
                    continue;
                }
                let slot = joints.get(vertex, lane) as usize;
                let joint = self
                    .palette
                    .as_ref()
                    .map_or(Joint::Slot(slot), |palette| Joint::Bound(palette[slot]));
                *result.entry(joint).or_default() += weight;
            }
        }
        let total = result.values().sum::<f64>();
        for weight in result.values_mut() {
            *weight /= total;
        }
    }
}

pub(crate) struct Context<'a> {
    glb: &'a Glb,
    nodes: Vec<Identity<'a>>,
    skins_by_mesh: Vec<Vec<&'a Value>>,
}

impl<'a> Context<'a> {
    pub(crate) fn new(glb: &'a Glb) -> Self {
        let nodes = glb.list("nodes");
        let mut skins_by_mesh = vec![Vec::new(); glb.list("meshes").len()];
        for node in nodes {
            if let Some((mesh, skin)) = node["mesh"]
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .zip(node.get("skin"))
            {
                if let Some(bindings) = skins_by_mesh.get_mut(mesh) {
                    if !bindings.contains(&skin) {
                        bindings.push(skin);
                    }
                }
            }
        }
        Self {
            glb,
            nodes: identities(nodes),
            skins_by_mesh,
        }
    }

    fn palette(&self, mesh: usize) -> Result<Option<Vec<Identity<'a>>>, String> {
        let mut first: Option<Vec<_>> = None;
        for skin in &self.skins_by_mesh[mesh] {
            let index = index(skin).ok_or("invalid skin index")?;
            let joints = self
                .glb
                .list("skins")
                .get(index)
                .and_then(|skin| skin["joints"].as_array())
                .filter(|joints| !joints.is_empty())
                .ok_or_else(|| format!("skin {index} needs a joint list"))?;
            let palette = joints
                .iter()
                .map(|node| {
                    index_node(node, &self.nodes)
                        .ok_or_else(|| format!("invalid joint node in skin {index}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if first.as_ref().is_some_and(|first| *first != palette) {
                return Err("mesh instances use different joint palettes".into());
            }
            first = Some(palette);
        }
        Ok(first)
    }

    fn read(
        &self,
        source: PrimitiveSource,
        vertices: usize,
    ) -> Result<Option<Weights<'a>>, String> {
        let attributes =
            &self.glb.list("meshes")[source.mesh]["primitives"][source.primitive]["attributes"];
        let attributes = attributes
            .as_object()
            .ok_or("primitive needs an attributes object")?;
        let sets = attributes
            .keys()
            .filter_map(|name| {
                name.strip_prefix("JOINTS_")
                    .or_else(|| name.strip_prefix("WEIGHTS_"))
            })
            .map(|suffix| {
                suffix
                    .parse::<usize>()
                    .map_err(|_| format!("invalid skinning attribute suffix {suffix:?}"))
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        let palette = self.palette(source.mesh)?;
        if sets.is_empty() {
            return if palette.is_some() {
                Err("skinned primitive needs JOINTS_0 and WEIGHTS_0".into())
            } else {
                Ok(None)
            };
        }
        let mut decoded = Vec::new();
        for set in sets {
            if set != decoded.len() {
                return Err(format!("missing skinning attribute set {}", decoded.len()));
            }
            let joints_name = format!("JOINTS_{set}");
            let weights_name = format!("WEIGHTS_{set}");
            let joints =
                self.read_accessor(attributes.get(&joints_name), &joints_name, vertices, false)?;
            let weights =
                self.read_accessor(attributes.get(&weights_name), &weights_name, vertices, true)?;
            for (lane, (&slot, &weight)) in joints.data.iter().zip(&weights.data).enumerate() {
                if !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
                    return Err(format!(
                        "{weights_name} vertex {} contains an invalid weight",
                        lane / 4
                    ));
                }
                if weight > 0.0 && palette.as_ref().is_some_and(|p| slot as usize >= p.len()) {
                    return Err(format!(
                        "{joints_name} vertex {} uses joint slot {slot} outside the palette",
                        lane / 4
                    ));
                }
            }
            decoded.push((joints, weights));
        }
        Ok(Some(Weights {
            palette,
            sets: decoded,
            vertices,
        }))
    }

    fn read_accessor(
        &self,
        accessor: Option<&Value>,
        name: &str,
        vertices: usize,
        weights: bool,
    ) -> Result<Accessor, String> {
        let id = accessor
            .and_then(index)
            .ok_or_else(|| format!("{name} requires an accessor index"))?;
        let spec = self
            .glb
            .list("accessors")
            .get(id)
            .ok_or_else(|| format!("{name} accessor {id} missing"))?;
        let normalized = spec["normalized"].as_bool().unwrap_or(false);
        let component = spec["componentType"].as_u64();
        let valid = match component {
            Some(5121 | 5123) => weights == normalized,
            Some(5126) => weights && !normalized,
            _ => false,
        };
        if !valid || spec["type"] != "VEC4" || spec["count"].as_u64() != Some(vertices as u64) {
            return Err(format!(
                "{name} must be a supported VEC4 accessor with {vertices} elements"
            ));
        }
        self.glb
            .accessor(id)
            .map_err(|error| format!("{name}: {error}"))
    }
}

fn index(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|n| usize::try_from(n).ok())
}

fn index_node<'a>(value: &Value, nodes: &[Identity<'a>]) -> Option<Identity<'a>> {
    nodes.get(index(value)?).copied()
}

pub(crate) fn compare(
    sides: [&Context; 2],
    primitives: [Option<(PrimitiveSource, usize)>; 2],
) -> WeightDiff {
    let read = |side: usize| match primitives[side] {
        Some((source, vertices)) => sides[side].read(source, vertices),
        None => Ok(None),
    };
    let (a, b) = match (read(0), read(1)) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            let mut result = WeightDiff::new("unverified");
            for (side, error) in [("A", a.err()), ("B", b.err())] {
                if let Some(error) = error {
                    result.issues.push(format!("{side}: {error}"));
                }
            }
            return result;
        }
    };
    let (a, b) = match (a, b) {
        (None, None) => return WeightDiff::new("absent"),
        (None, Some(_)) => return WeightDiff::new("added"),
        (Some(_), None) => return WeightDiff::new("removed"),
        (Some(a), Some(b)) if a.vertices != b.vertices => {
            return WeightDiff::new("different vertex counts")
        }
        (Some(a), Some(b)) => (a, b),
    };
    let (mut left, mut right) = (BTreeMap::new(), BTreeMap::new());
    let mut result = WeightDiff::new("same");
    let mut changed = 0;
    let mut max_delta: f64 = 0.0;
    for vertex in 0..a.vertices {
        a.influences(vertex, &mut left);
        b.influences(vertex, &mut right);
        let delta_left = left
            .iter()
            .map(|(id, w)| (w - right.get(id).unwrap_or(&0.0)).abs());
        let delta_right = right
            .iter()
            .filter(|(id, _)| !left.contains_key(id))
            .map(|(_, w)| *w);
        let delta = delta_left.chain(delta_right).fold(0.0, f64::max);
        max_delta = max_delta.max(delta);
        if delta > TOLERANCE {
            result.first_vertex.get_or_insert(vertex);
            changed += 1;
        }
    }
    if changed > 0 {
        result.status = "changed";
    }
    result.changed_vertices = Some(changed);
    result.max_delta = Some(max_delta);
    result
}
