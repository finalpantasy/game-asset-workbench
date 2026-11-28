//! Compare where the active scene places its mesh instances.
use crate::{
    anim::Mat4,
    clip_diff::{identities, Identity},
    glb::Glb,
    scene::SceneInstances,
    weights::mat_diff,
};
use std::collections::{BTreeMap, BTreeSet};

const TOLERANCE: f32 = 1e-5;

#[derive(Default)]
pub struct SceneDiff {
    pub instances: Vec<InstanceDiff>,
    pub issues: Vec<String>,
}

impl SceneDiff {
    pub fn status(&self) -> &'static str {
        if !self.issues.is_empty() {
            "unverified"
        } else if self.instances.is_empty() {
            "same"
        } else {
            "changed"
        }
    }
}

pub struct InstanceDiff {
    pub name: String,
    pub slot: Option<usize>,
    pub a_node: Option<usize>,
    pub b_node: Option<usize>,
    pub a_mesh: Option<usize>,
    pub b_mesh: Option<usize>,
    pub a_translation: Option<[f32; 3]>,
    pub b_translation: Option<[f32; 3]>,
    pub changes: Vec<&'static str>,
}

impl InstanceDiff {
    pub fn label(&self) -> String {
        self.slot.map_or_else(
            || self.name.clone(),
            |slot| format!("{} [instance {slot}]", self.name),
        )
    }

    pub fn description(&self) -> String {
        self.changes.join(", ").replace('_', " ")
    }
}

struct Instance<'a> {
    node: usize,
    mesh: usize,
    mesh_identity: Identity<'a>,
    world: Mat4,
}

type InstanceKey<'a> = (Identity<'a>, Option<usize>);

fn snapshot(glb: &Glb) -> Result<BTreeMap<InstanceKey<'_>, Instance<'_>>, String> {
    let scene = SceneInstances::read(glb)?;
    let nodes = identities(glb.list("nodes"));
    let meshes = identities(glb.list("meshes"));
    let world = scene.world(None, 0.0);
    let mut result = BTreeMap::new();
    for instance in scene.instances {
        let (node, mesh) = (instance.node, instance.mesh);
        let matrix = instance.world(&world);
        if matrix.iter().any(|v| !v.is_finite()) {
            return Err(format!("node {node} has a nonfinite world transform"));
        }
        result.insert(
            (nodes[node], instance.slot),
            Instance {
                node,
                mesh,
                mesh_identity: meshes[mesh],
                world: matrix,
            },
        );
    }
    Ok(result)
}

pub(crate) fn compare(a: &Glb, b: &Glb) -> SceneDiff {
    let mut result = SceneDiff::default();
    let (a, b) = match (snapshot(a), snapshot(b)) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            for (side, error) in [("A", a.err()), ("B", b.err())] {
                if let Some(error) = error {
                    result.issues.push(format!("{side}: {error}"));
                }
            }
            return result;
        }
    };
    let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
    let translation = |i: &Instance| [i.world[12], i.world[13], i.world[14]];
    for &key in keys {
        let (left, right) = (a.get(&key), b.get(&key));
        let mut changes = Vec::new();
        match (left, right) {
            (Some(a), Some(b)) => {
                if a.mesh_identity != b.mesh_identity {
                    changes.push("mesh_binding");
                }
                let (linear, delta) = mat_diff(&a.world, &b.world);
                if delta > TOLERANCE {
                    changes.push("translation");
                }
                if linear > TOLERANCE {
                    changes.push("linear_transform");
                }
            }
            (None, Some(_)) => changes.push("added"),
            (Some(_), None) => changes.push("removed"),
            (None, None) => unreachable!(),
        }
        if changes.is_empty() {
            continue;
        }
        let (id, slot) = key;
        let name = match id {
            Identity::Named(name, _) => name.to_owned(),
            Identity::Unnamed(index) => format!("node {index}"),
        };
        result.instances.push(InstanceDiff {
            name,
            slot,
            a_node: left.map(|i| i.node),
            b_node: right.map(|i| i.node),
            a_mesh: left.map(|i| i.mesh),
            b_mesh: right.map(|i| i.mesh),
            a_translation: left.map(translation),
            b_translation: right.map(translation),
            changes,
        });
    }
    result
}
