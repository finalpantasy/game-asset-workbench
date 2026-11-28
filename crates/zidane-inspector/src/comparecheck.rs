use serde::Serialize;
use std::path::Path;
use wb_core::{
    analysis::Parts,
    diff::{self, ModelDiff},
    image_textures, Model, Texture,
};

pub struct Pair {
    pub a: Model,
    pub b: Model,
    pub at: Vec<Option<Texture>>,
    pub bt: Vec<Option<Texture>>,
    pub diff: ModelDiff,
}

impl Pair {
    pub fn open(
        a_path: &Path,
        b_path: &Path,
        parts: Option<&Parts>,
        tol: u8,
    ) -> Result<Self, String> {
        let open = |side, path: &Path| {
            Model::open(path).map_err(|error| format!("{side} {}: {error}", path.display()))
        };
        let (a, b) = (open("A", a_path)?, open("B", b_path)?);
        let (at, bt) = (image_textures(&a), image_textures(&b));
        let diff = diff::diff(&a, &at, &b, &bt, parts, tol);
        Ok(Self { a, b, at, bt, diff })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Textures,
    Meshes,
    Weights,
    Joints,
    Clips,
    Materials,
    Rig,
    Scene,
}

impl Section {
    pub const ALL: [Self; 8] = [
        Self::Textures,
        Self::Meshes,
        Self::Weights,
        Self::Joints,
        Self::Clips,
        Self::Materials,
        Self::Rig,
        Self::Scene,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Textures => "textures",
            Self::Meshes => "meshes",
            Self::Weights => "weights",
            Self::Joints => "joints",
            Self::Clips => "clips",
            Self::Materials => "materials",
            Self::Rig => "rig",
            Self::Scene => "scene",
        }
    }

    pub fn parse(value: &str) -> Result<Vec<Self>, String> {
        if value == "all" {
            return Ok(Self::ALL.into());
        }
        let mut selected = Vec::new();
        for item in value.split(',').map(str::trim) {
            let section = Self::ALL.into_iter().find(|s| s.name() == item)
                .ok_or_else(|| format!("invalid --fail-on section {item:?}; choose textures, materials, meshes, weights, joints, rig, scene, clips or all"))?;
            if !selected.contains(&section) {
                selected.push(section);
            }
        }
        Ok(selected)
    }
}

#[derive(Serialize)]
struct SectionResult {
    section: Section,
    changed: bool,
    issues: Vec<String>,
}

#[derive(Serialize)]
pub struct Check {
    pub exit_code: u8,
    status: &'static str,
    sections: Vec<SectionResult>,
}

impl Check {
    pub fn run(
        selected: &[Section],
        diff: &ModelDiff,
        models: [&Model; 2],
        textures: [&[Option<Texture>]; 2],
    ) -> Option<Self> {
        if selected.is_empty() {
            return None;
        }
        let mut sections = Vec::new();
        for &section in selected {
            let mut issues = Vec::new();
            let changed =
                match section {
                    Section::Textures => {
                        for (side, (model, decoded)) in
                            ["A", "B"].into_iter().zip(models.into_iter().zip(textures))
                        {
                            for (index, _) in decoded
                                .iter()
                                .enumerate()
                                .filter(|(_, image)| image.is_none())
                            {
                                issues.push(format!(
                                    "{side} image {index} ({}): pixel data could not be decoded",
                                    model.images[index].name
                                ));
                            }
                        }
                        diff.textures.iter().any(|row| {
                            let readable = |side: usize, index: Option<usize>| {
                                index.is_none_or(|i| textures[side][i].is_some())
                            };
                            readable(0, row.a_index)
                                && readable(1, row.b_index)
                                && row.status() != "same"
                        })
                    }
                    Section::Meshes => diff.meshes.iter().any(|row| row.status() != "same"),
                    Section::Weights => {
                        for row in &diff.meshes {
                            issues.extend(row.weights.issues.iter().map(|issue| {
                                format!("{} [{}]: {issue}", row.name, row.location())
                            }));
                        }
                        diff.meshes.iter().any(|row| row.weights.changed())
                    }
                    Section::Materials => {
                        for row in &diff.meshes {
                            issues.extend(row.material.issues.iter().map(|issue| {
                                format!("{} [{}]: {issue}", row.name, row.location())
                            }));
                        }
                        diff.meshes
                            .iter()
                            .any(|row| row.material.status == "changed")
                    }
                    Section::Joints => !diff.joints_same,
                    Section::Rig => {
                        issues.extend(diff.rig.issues.iter().cloned());
                        diff.rig.changed()
                    }
                    Section::Scene => {
                        issues.extend(diff.scene.issues.iter().cloned());
                        !diff.scene.instances.is_empty()
                    }
                    Section::Clips => {
                        for (side, model) in ["A", "B"].into_iter().zip(models) {
                            if model
                                .glb
                                .json
                                .get("animations")
                                .is_some_and(|value| !value.is_array())
                            {
                                issues.push(format!("{side}: animations must be an array"));
                            }
                        }
                        for clip in &diff.clip_diffs {
                            for issue in &clip.issues {
                                issues.push(format!("clip {}: {issue}", clip.name));
                            }
                            for channel in &clip.channels {
                                for issue in &channel.issues {
                                    issues.push(format!(
                                        "clip {}, {}: {issue}",
                                        clip.name, channel.target
                                    ));
                                }
                            }
                        }
                        diff.clip_diffs
                            .iter()
                            .any(|row| matches!(row.status, "added" | "removed" | "changed"))
                    }
                };
            sections.push(SectionResult {
                section,
                changed,
                issues,
            });
        }
        let (status, exit_code) = if sections.iter().any(|s| !s.issues.is_empty()) {
            ("unverified", 1)
        } else if sections.iter().any(|s| s.changed) {
            ("changed", 2)
        } else {
            ("passed", 0)
        };
        Some(Self {
            exit_code,
            status,
            sections,
        })
    }

    pub fn changed_in(&self, selected: &[Section]) -> bool {
        self.sections
            .iter()
            .any(|result| result.changed && selected.contains(&result.section))
    }

    pub fn changed_sections(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.sections
            .iter()
            .filter(|result| result.changed)
            .map(|result| result.section.name())
    }

    pub fn print(&self) {
        println!("check      {}", self.status);
        for result in &self.sections {
            let status = match (result.changed, result.issues.is_empty()) {
                (true, true) => "changed",
                (false, true) => "same",
                (true, false) => "changed, incomplete",
                (false, false) => "unverified",
            };
            println!("  {}  {status}", result.section.name());
            for issue in &result.issues {
                println!("    {issue}");
            }
        }
    }
}
