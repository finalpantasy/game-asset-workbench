use crate::Args;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const USAGE: &str = "  gaw character-scene --references DIR --body RIGGED.glb --out-dir NEW [--blender EXE]
      [--face FACE.glb [--face-bone NAME]] [--hair HAIR.glb [--hair-bone NAME]] [--armor ARMOR.glb [--armor-bone NAME]]
      Creates and reopens a Blender scene with packed reference planes and editable layers on one rig.
      Supply compatible skinned layers or a body bone for each unskinned rigid layer.";

pub const ROLES: [&str; 3] = ["face", "hair", "armor"];

#[derive(Clone, Default)]
pub struct Part {
    pub model: Option<PathBuf>,
    pub bone: String,
}

#[derive(Clone, Default)]
pub struct Inputs {
    pub references: Option<PathBuf>,
    pub body: Option<PathBuf>,
    pub parts: [Part; 3],
}

impl Inputs {
    pub fn from_args(args: &Args) -> Self {
        let path = |flag: &str| args.opt(flag).map(PathBuf::from);
        Self {
            references: path("--references"),
            body: path("--body"),
            parts: ROLES.map(|role| Part {
                model: path(&format!("--{role}")),
                bone: args
                    .opt(&format!("--{role}-bone"))
                    .unwrap_or_default()
                    .to_owned(),
            }),
        }
    }

    pub fn ready(&self) -> bool {
        self.references.is_some() && self.body.is_some()
    }
}

fn input_path(path: &Path) -> Result<PathBuf, String> {
    if !path.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    std::path::absolute(path).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn build(inputs: &Inputs, out: &Path, blender: Option<&str>) -> Result<Value, String> {
    let references = inputs
        .references
        .as_deref()
        .ok_or("Choose the aligned references folder")?;
    let body = inputs.body.as_deref().ok_or("Choose the rigged body GLB")?;
    for name in [
        "reference-report.json",
        "aligned-front.png",
        "aligned-side.png",
    ] {
        if !references.join(name).is_file() {
            return Err(format!("{} is missing {name}", references.display()));
        }
    }
    let references = std::path::absolute(references).map_err(|error| error.to_string())?;
    let blender = crate::relayoutjob::find_blender(blender)?;
    let script = crate::relayoutjob::tool_script("character_scene.py");
    let mut command = Command::new(blender);
    command
        .args([
            "-b",
            "--factory-startup",
            "--disable-autoexec",
            "--python-exit-code",
            "1",
            "--python",
        ])
        .arg(script)
        .args(["--", "--references"])
        .arg(references)
        .arg("--body")
        .arg(input_path(body)?);
    for (role, part) in ROLES.into_iter().zip(&inputs.parts) {
        let bone = part.bone.trim();
        if let Some(model) = &part.model {
            command.arg(format!("--{role}")).arg(input_path(model)?);
        } else if !bone.is_empty() {
            return Err(format!("Choose a {role} GLB before setting its bone"));
        }
        if !bone.is_empty() {
            command.arg(format!("--{role}-bone={bone}"));
        }
    }
    let out = crate::relayoutjob::check_dir(out)?;
    command
        .arg("--out-dir")
        .arg(std::path::absolute(&out).map_err(|error| error.to_string())?);
    let (status, message) = crate::reviewjob::run_command(command)?;
    if !status.success() {
        return Err(if message.is_empty() {
            format!("Blender stopped ({status})")
        } else {
            message
        });
    }
    let report = out.join("character-scene.json");
    let value: Value = serde_json::from_slice(
        &std::fs::read(&report).map_err(|error| format!("{}: {error}", report.display()))?,
    )
    .map_err(|error| format!("{}: {error}", report.display()))?;
    if value["readback"]["passed"] != true || !out.join("character.blend").is_file() {
        return Err("Blender did not verify the saved character scene".into());
    }
    Ok(value)
}

pub fn run(args: &Args) -> Result<(), String> {
    let output = args.opt("--out-dir").ok_or("--out-dir NEW is required")?;
    let report = build(
        &Inputs::from_args(args),
        Path::new(output),
        args.opt("--blender"),
    )?;
    let layers = report["layers"]
        .as_object()
        .map_or(0, |layers| layers.len());
    println!("Saved and reopened character.blend with {layers} editable layers in {output}");
    Ok(())
}
