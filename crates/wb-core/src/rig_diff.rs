//! Compare skin definitions and bindings across two exports.
use crate::{
    anim::{read_skin, Mat4},
    clip_diff::{identities, Identity},
    weights::mat_diff,
    Model,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const TOLERANCE: f32 = 1e-5;

pub struct RigDiff {
    pub skins: Vec<SkinDiff>,
    pub bindings: Vec<BindingDiff>,
    pub issues: Vec<String>,
}

impl RigDiff {
    pub fn status(&self) -> &'static str {
        if !self.issues.is_empty() {
            "unverified"
        } else if self.changed() {
            "changed"
        } else {
            "same"
        }
    }

    pub fn changed(&self) -> bool {
        !self.bindings.is_empty()
            || self
                .skins
                .iter()
                .any(|skin| matches!(skin.status, "added" | "removed" | "changed"))
    }
}

pub struct SkinDiff {
    pub name: String,
    pub a_index: Option<usize>,
    pub b_index: Option<usize>,
    pub status: &'static str,
    pub root_changed: bool,
    pub joints: Vec<JointDiff>,
}

pub struct JointDiff {
    pub name: String,
    pub a_index: Option<usize>,
    pub b_index: Option<usize>,
    pub changes: Vec<&'static str>,
}

pub struct BindingDiff {
    pub node: String,
    pub a_node_index: Option<usize>,
    pub b_node_index: Option<usize>,
    pub a_skin_index: Option<usize>,
    pub b_skin_index: Option<usize>,
}

impl BindingDiff {
    pub fn description(&self) -> String {
        let index = |i: Option<usize>| i.map_or_else(|| "none".into(), |i| i.to_string());
        format!(
            "{} skin binding ({} → {})",
            self.node,
            index(self.a_skin_index),
            index(self.b_skin_index)
        )
    }
}

struct Joint<'a> {
    slot: usize,
    parent: Option<Identity<'a>>,
    world: Mat4,
    inverse_bind: Mat4,
}

struct Skin<'a> {
    root: Option<Identity<'a>>,
    joints: BTreeMap<Identity<'a>, Joint<'a>>,
}

struct Context<'a> {
    model: &'a Model,
    nodes: Vec<Identity<'a>>,
    skins: Vec<Identity<'a>>,
    world: Vec<Mat4>,
}

impl<'a> Context<'a> {
    fn new(model: &'a Model) -> Self {
        Self {
            model,
            nodes: identities(model.glb.list("nodes")),
            skins: identities(model.glb.list("skins")),
            world: model
                .rig
                .as_ref()
                .map_or_else(Vec::new, |rig| rig.rest_world()),
        }
    }

    fn skin(&self, index: usize) -> Result<Skin<'a>, String> {
        let rig = self.model.rig.as_ref().ok_or("missing node hierarchy")?;
        let record = &self.model.glb.list("skins")[index];
        let root = record
            .get("skeleton")
            .map(|node| {
                table_index(node, self.nodes.len())
                    .map(|i| self.nodes[i])
                    .ok_or("invalid skeleton root index")
            })
            .transpose()?;
        let (nodes, inverse_binds) = if index == 0 {
            (rig.joints.clone(), rig.inverse_binds().to_vec())
        } else {
            read_skin(&self.model.glb, record)?
        };
        let parents = rig.parents_of_joints(&nodes);
        let mut joints = BTreeMap::new();
        for (slot, (&node, inverse_bind)) in nodes.iter().zip(inverse_binds).enumerate() {
            let world = self.world[node];
            if world.iter().any(|value| !value.is_finite()) {
                return Err(format!("joint slot {slot} has a nonfinite rest matrix"));
            }
            let parent = parents[slot].map(|parent| self.nodes[nodes[parent]]);
            joints.insert(
                self.nodes[node],
                Joint {
                    slot,
                    parent,
                    world,
                    inverse_bind,
                },
            );
        }
        Ok(Skin { root, joints })
    }

    fn bindings(
        &self,
        side: &str,
        issues: &mut Vec<String>,
    ) -> BTreeMap<Identity<'a>, (usize, usize)> {
        if self
            .model
            .glb
            .json
            .get("skins")
            .is_some_and(|v| !v.is_array())
        {
            issues.push(format!("{side}: skins must be an array"));
        }
        let mut bindings = BTreeMap::new();
        for (node, record) in self.model.glb.list("nodes").iter().enumerate() {
            if let Some(id) = record.get("skin") {
                match table_index(id, self.skins.len()) {
                    Some(skin) => {
                        bindings.insert(self.nodes[node], (node, skin));
                    }
                    None => issues.push(format!("{side}: node {node} refers to an invalid skin")),
                }
            }
        }
        bindings
    }
}

fn table_index(value: &Value, count: usize) -> Option<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < count)
}

fn label(id: Identity, prefix: &str) -> String {
    match id {
        Identity::Named(name, _) => name.into(),
        Identity::Unnamed(index) => format!("{prefix} {index}"),
    }
}

fn differs(a: &Mat4, b: &Mat4) -> bool {
    let (linear, position) = mat_diff(a, b);
    linear > TOLERANCE || position > TOLERANCE
}

fn compare_joints(a: &Skin, b: &Skin) -> Vec<JointDiff> {
    let ids: BTreeSet<_> = a.joints.keys().chain(b.joints.keys()).collect();
    let mut rows = Vec::new();
    for &id in ids {
        let (left, right) = (a.joints.get(&id), b.joints.get(&id));
        let mut changes = Vec::new();
        match (left, right) {
            (Some(a), Some(b)) => {
                if a.parent != b.parent {
                    changes.push("parent");
                }
                if differs(&a.world, &b.world) {
                    changes.push("rest_transform");
                }
                if differs(&a.inverse_bind, &b.inverse_bind) {
                    changes.push("inverse_bind");
                }
            }
            (None, Some(_)) => changes.push("added"),
            (Some(_), None) => changes.push("removed"),
            (None, None) => unreachable!(),
        }
        if !changes.is_empty() {
            rows.push(JointDiff {
                name: label(id, "node"),
                a_index: left.map(|j| j.slot),
                b_index: right.map(|j| j.slot),
                changes,
            });
        }
    }
    rows
}

pub(crate) fn compare(a: &Model, b: &Model) -> RigDiff {
    let sides = [Context::new(a), Context::new(b)];
    let indices = |side: usize| {
        sides[side]
            .skins
            .iter()
            .copied()
            .enumerate()
            .map(|(index, id)| (id, index))
            .collect::<BTreeMap<_, _>>()
    };
    let [a_skins, b_skins] = [indices(0), indices(1)];
    let ids: BTreeSet<_> = a_skins.keys().chain(b_skins.keys()).collect();
    let mut result = RigDiff {
        skins: Vec::new(),
        bindings: Vec::new(),
        issues: Vec::new(),
    };

    for &id in ids {
        let a_index = a_skins.get(&id).copied();
        let b_index = b_skins.get(&id).copied();
        let mut row = SkinDiff {
            name: label(id, "skin"),
            a_index,
            b_index,
            status: "same",
            root_changed: false,
            joints: Vec::new(),
        };
        let a = a_index.map(|i| sides[0].skin(i)).transpose();
        let b = b_index.map(|i| sides[1].skin(i)).transpose();
        match (a, b) {
            (Ok(Some(a)), Ok(Some(b))) => {
                row.root_changed = a.root != b.root;
                row.joints = compare_joints(&a, &b);
                if row.root_changed || !row.joints.is_empty() {
                    row.status = "changed";
                }
            }
            (Ok(None), Ok(Some(_))) => row.status = "added",
            (Ok(Some(_)), Ok(None)) => row.status = "removed",
            (Ok(None), Ok(None)) => unreachable!(),
            (a, b) => {
                row.status = "unverified";
                for (side, index, issue) in [("A", a_index, a.err()), ("B", b_index, b.err())] {
                    if let (Some(index), Some(issue)) = (index, issue) {
                        result.issues.push(format!("{side} skin {index}: {issue}"));
                    }
                }
            }
        }
        result.skins.push(row);
    }

    let a_bindings = sides[0].bindings("A", &mut result.issues);
    let b_bindings = sides[1].bindings("B", &mut result.issues);
    let ids: BTreeSet<_> = a_bindings.keys().chain(b_bindings.keys()).collect();
    for &id in ids {
        let (a, b) = (a_bindings.get(&id), b_bindings.get(&id));
        if a.map(|&(_, skin)| sides[0].skins[skin]) != b.map(|&(_, skin)| sides[1].skins[skin]) {
            result.bindings.push(BindingDiff {
                node: label(id, "node"),
                a_node_index: a.map(|&(node, _)| node),
                b_node_index: b.map(|&(node, _)| node),
                a_skin_index: a.map(|&(_, skin)| skin),
                b_skin_index: b.map(|&(_, skin)| skin),
            });
        }
    }
    result
}
