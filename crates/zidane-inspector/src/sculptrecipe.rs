use crate::{output, project, Args};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use wb_core::edit::{self, Sculpt, Topo};
use wb_core::geom::{cross, dist, dot, len, sub, V3};
use wb_core::{glb::Glb, Model};

pub const USAGE: &str = "  gaw sculpt MODEL.glb RECIPE.json --out-dir NEW [--review-clip NAME [--review-samples 2..120]]
      Replays localized bind-pose brushes or saved welded vertex edits. Exports an edited GLB and a report.
      Review a named clip to compare matching edited edges at the same sample times.";
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_GROUP_VISITS: usize = 40_000_000;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum Brush {
    Grab { offset: V3 },
    Smooth { strength: f32 },
    Inflate { strength: f32 },
    Deflate { strength: f32 },
    Flatten { strength: f32 },
}

impl Brush {
    fn apply(
        self,
        topo: &Topo,
        positions: &mut [V3],
        center: V3,
        radius: f32,
        allow: &[f32],
        mirror: bool,
    ) -> Result<(), String> {
        let (sculpt, strength) = match self {
            Self::Grab { offset } => {
                if !finite(&offset) {
                    return Err("Grab offset must be finite".into());
                }
                let grab = edit::grab_begin(topo, positions, center, radius, allow, mirror);
                edit::grab_apply(&grab, positions, offset);
                return Ok(());
            }
            Self::Smooth { strength } => (Sculpt::Smooth, strength),
            Self::Inflate { strength } => (Sculpt::Inflate, strength),
            Self::Deflate { strength } => (Sculpt::Deflate, strength),
            Self::Flatten { strength } => (Sculpt::Flatten, strength),
        };
        if !(0.0..=1.0).contains(&strength) {
            return Err("Brush strength must be between zero and one".into());
        }
        edit::dab(
            topo, positions, sculpt, center, radius, strength, allow, mirror,
        );
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VertexEdit {
    anchor: [usize; 2],
    from: V3,
    to: V3,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Brush {
        center: V3,
        radius: f32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        meshes: Vec<usize>,
        #[serde(default)]
        mirror: bool,
        brush: Brush,
    },
    Vertices {
        changes: Vec<VertexEdit>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    schema_version: u32,
    steps: Vec<Step>,
}

fn finite(point: &V3) -> bool {
    point.iter().all(|v| v.is_finite())
}

impl Recipe {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut data = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut data))
            .map_err(|err| format!("{}: {err}", path.display()))?;
        if data.len() as u64 > MAX_BYTES {
            return Err("Sculpt recipe exceeds the 16 MiB input limit".into());
        }
        let recipe: Self =
            serde_json::from_slice(&data).map_err(|err| format!("{}: {err}", path.display()))?;
        if recipe.schema_version != 1 || recipe.steps.is_empty() {
            return Err("Expected sculpt recipe schema_version 1 with at least one step".into());
        }
        Ok(recipe)
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|err| err.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Sculpt recipe exceeds the 16 MiB input limit".into());
        }
        Ok(bytes)
    }

    pub fn save_vertices(path: &Path, topo: &Topo, after: &[V3]) -> Result<(), String> {
        let changes: Vec<_> = topo
            .rest
            .iter()
            .zip(after)
            .enumerate()
            .filter_map(|(i, (&from, &to))| {
                (from != to).then(|| {
                    let (mesh, vertex) = topo.members[i][0];
                    VertexEdit {
                        anchor: [mesh as usize, vertex as usize],
                        from,
                        to,
                    }
                })
            })
            .collect();
        if changes.is_empty() {
            return Err("Move some vertices before saving a shape recipe".into());
        }
        let recipe = Self {
            schema_version: 1,
            steps: vec![Step::Vertices { changes }],
        };
        let path = project::get().ensure_not_game(path)?;
        let bytes = recipe.bytes()?;
        output::write_new(&path, bytes.as_slice(), bytes.len() as u64)
    }

    pub fn apply(&self, topo: &Topo, start: &[V3], limit: &[f32]) -> Result<Vec<V3>, String> {
        if start.len() != topo.groups()
            || limit.len() != topo.groups()
            || start.iter().any(|v| !finite(v))
        {
            return Err("The model has invalid shape data".into());
        }
        let mut positions = start.to_vec();
        let mut work = MAX_GROUP_VISITS;
        for (i, step) in self.steps.iter().enumerate() {
            self.apply_step(step, topo, &mut positions, limit, &mut work)
                .map_err(|err| format!("Sculpt step {}: {err}", i + 1))?;
            if positions.iter().any(|v| !finite(v)) {
                return Err(format!(
                    "Sculpt step {} produced non-finite positions",
                    i + 1
                ));
            }
        }
        if positions == start {
            return Err("No vertices moved. Check the brush radius, mesh scope, or locks.".into());
        }
        Ok(positions)
    }

    fn apply_step(
        &self,
        step: &Step,
        topo: &Topo,
        poses: &mut [V3],
        limit: &[f32],
        work: &mut usize,
    ) -> Result<(), String> {
        let cost = match step {
            Step::Brush { .. } => topo.groups().saturating_add(topo.tri_groups.len()),
            Step::Vertices { changes } => changes.len(),
        };
        *work = work
            .checked_sub(cost.max(1))
            .ok_or("Sculpt recipe is too large for one pass")?;
        match step {
            Step::Brush {
                center,
                radius,
                meshes,
                mirror,
                brush,
            } => {
                if !finite(center) || !radius.is_finite() || *radius <= 0.0 {
                    return Err("Brush needs a finite center and positive radius".into());
                }
                if meshes.iter().any(|&i| i >= topo.vgroup.len()) {
                    return Err("Mesh scope contains an unknown mesh index".into());
                }
                let selected: BTreeSet<_> = meshes.iter().copied().collect();
                let allowed: Vec<_> = topo
                    .members
                    .iter()
                    .zip(limit)
                    .map(|(members, &weight)| {
                        if selected.is_empty()
                            || members
                                .iter()
                                .all(|&(mesh, _)| selected.contains(&(mesh as usize)))
                        {
                            weight
                        } else {
                            0.0
                        }
                    })
                    .collect();
                brush.apply(topo, poses, *center, *radius, &allowed, *mirror)
            }
            Step::Vertices { changes } => {
                let mut seen = BTreeSet::new();
                for change in changes {
                    let [mesh, vertex] = change.anchor;
                    let group = topo
                        .vgroup
                        .get(mesh)
                        .and_then(|v| v.get(vertex))
                        .copied()
                        .ok_or_else(|| format!("Unknown vertex anchor {mesh}/{vertex}"))?
                        as usize;
                    if !seen.insert(group) {
                        return Err(format!(
                            "Vertex anchor {mesh}/{vertex} repeats a welded group"
                        ));
                    }
                    if poses[group] != change.from || !finite(&change.to) {
                        return Err(format!(
                            "Vertex anchor {mesh}/{vertex} does not match the expected position"
                        ));
                    }
                    if limit[group] < 1.0 && change.to != change.from {
                        return Err(format!(
                            "Vertex anchor {mesh}/{vertex} falls outside the fully editable area"
                        ));
                    }
                    poses[group] = change.to;
                }
                Ok(())
            }
        }
    }
}

#[derive(Serialize)]
pub struct ShapeStats {
    pub moved_groups: usize,
    moved_vertices: usize,
    affected_meshes: Vec<usize>,
    max_displacement: f32,
    touched_triangles: usize,
    pub collapsed_triangles: usize,
    pub reversed_triangles: usize,
}

impl ShapeStats {
    pub fn measure(topo: &Topo, before: &[V3], after: &[V3]) -> Self {
        let changed: Vec<_> = before.iter().zip(after).map(|(a, b)| a != b).collect();
        let mut affected = BTreeSet::new();
        let mut moved_vertices = 0;
        let mut max_displacement = 0.0f32;
        for (i, moved) in changed.iter().enumerate() {
            if *moved {
                affected.extend(topo.members[i].iter().map(|&(m, _)| m as usize));
                moved_vertices += topo.members[i].len();
                max_displacement = max_displacement.max(dist(before[i], after[i]));
            }
        }
        let mut touched_triangles = 0;
        let mut collapsed_triangles = 0;
        let mut reversed_triangles = 0;
        for tri in topo
            .tri_groups
            .iter()
            .filter(|tri| tri.iter().any(|&g| changed[g as usize]))
        {
            touched_triangles += 1;
            let normal = |positions: &[V3]| {
                let [a, b, c] = tri.map(|g| positions[g as usize]);
                cross(sub(b, a), sub(c, a))
            };
            let (old, new) = (normal(before), normal(after));
            let old_area = len(old);
            if old_area > 0.0 {
                if len(new) <= old_area * 1e-5 {
                    collapsed_triangles += 1;
                } else if dot(old, new) < 0.0 {
                    reversed_triangles += 1;
                }
            }
        }
        Self {
            moved_groups: changed.into_iter().filter(|yes| *yes).count(),
            moved_vertices,
            affected_meshes: affected.into_iter().collect(),
            max_displacement,
            touched_triangles,
            collapsed_triangles,
            reversed_triangles,
        }
    }
}

fn verify_non_shape(before: &Glb, output: &[u8]) -> Result<(), String> {
    let after = Glb::parse(output)?;
    if !after.bin().starts_with(before.bin()) {
        return Err("The GLB edit changed original binary data".into());
    }
    let mut readback = after.json;
    for field in ["accessors", "bufferViews"] {
        readback[field]
            .as_array_mut()
            .ok_or("Missing output accessor data")?
            .truncate(before.list(field).len());
    }
    readback["buffers"][0]["byteLength"] = before.json["buffers"][0]["byteLength"].clone();
    for (mesh, entry) in before.list("meshes").iter().enumerate() {
        for (part, primitive) in entry["primitives"]
            .as_array()
            .ok_or("Missing mesh primitives")?
            .iter()
            .enumerate()
        {
            let attrs = readback["meshes"][mesh]["primitives"][part]["attributes"]
                .as_object_mut()
                .ok_or("Missing output attributes")?;
            for field in ["POSITION", "NORMAL"] {
                if let Some(value) = primitive["attributes"].get(field) {
                    attrs.insert(field.into(), value.clone());
                } else {
                    attrs.remove(field);
                }
            }
        }
    }
    if readback != before.json {
        return Err("The GLB edit changed metadata outside the shape accessors".into());
    }
    Ok(())
}

#[derive(Serialize)]
struct Report<'a> {
    schema_version: u32,
    steps: usize,
    non_shape_data_verified: bool,
    #[serde(flatten)]
    shape: &'a ShapeStats,
    #[serde(skip_serializing_if = "Option::is_none")]
    motion: Option<crate::sculptmotion::Motion>,
}

pub fn run(args: &Args) -> Result<(), String> {
    if args.flag("--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let [model, recipe]: [PathBuf; 2] = args.positionals().try_into().map_err(|_| USAGE)?;
    let out = args
        .opt("--out-dir")
        .filter(|out| !out.starts_with("--"))
        .ok_or(USAGE)?;
    let review = args.flag("--review-clip");
    let review_samples = args.flag("--review-samples");
    if args.0.len() != 4 + 2 * (usize::from(review) + usize::from(review_samples))
        || (review_samples && !review)
    {
        return Err(USAGE.into());
    }
    let out = project::get().ensure_not_game(Path::new(out))?;
    output::check_new(&out)?;
    let model = Model::open(&model)?;
    if model.meshes.is_empty() || model.meshes.iter().flat_map(|m| &m.pos).any(|v| !finite(v)) {
        return Err("The model must have finite vertex coordinates".into());
    }
    let recipe = Recipe::open(&recipe)?;
    let topo = Topo::build(&model);
    let positions = recipe.apply(&topo, &topo.rest, &vec![1.0; topo.groups()])?;
    let stats = ShapeStats::measure(&topo, &topo.rest, &positions);
    let edited = edit::write_positions(&model, &topo, &positions)?;
    verify_non_shape(&model.glb, &edited)?;
    let motion = if review {
        let clip = args
            .opt("--review-clip")
            .filter(|s| !s.starts_with("--"))
            .ok_or("--review-clip needs a clip name")?;
        let samples = crate::sculptmotion::sample_count(args.opt("--review-samples"))?;
        Some(crate::sculptmotion::analyze(
            &model,
            &Model::from_bytes(&edited)?,
            clip,
            samples,
        )?)
    } else {
        None
    };
    let report = Report {
        schema_version: 1,
        steps: recipe.steps.len(),
        non_shape_data_verified: true,
        shape: &stats,
        motion,
    };
    let bytes = [
        ("edited.glb", edited),
        ("sculpt.json", recipe.bytes()?),
        (
            "shape-report.json",
            serde_json::to_vec_pretty(&report).map_err(|err| err.to_string())?,
        ),
    ];
    std::fs::create_dir(&out).map_err(|err| format!("{}: {err}", out.display()))?;
    for (name, data) in bytes {
        output::write_new(&out.join(name), data.as_slice(), data.len() as u64)?;
    }
    println!(
        "Moved {} welded groups. Verified non-shape data in {}",
        stats.moved_groups,
        out.display()
    );
    Ok(())
}
