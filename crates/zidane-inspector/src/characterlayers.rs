use crate::{output, relayoutjob, reviewjob, Args};
use image::RgbaImage;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const USAGE: &str = "  gaw character-layer-check SCENE.blend --out-dir NEW [--clip NAME] [--samples 2..24] [--blender EXE]
      Locate body surface crossings with Face, Hair, and Armor at rest and through an optional action.
      Writes layer-check.json and a front/side overlay of the pose with the most new crossings.";
pub const DEFAULT_SAMPLES: u32 = 5;
pub const SAMPLE_RANGE: std::ops::RangeInclusive<u32> = 2..=24;

#[derive(Clone)]
pub struct Job {
    pub scene: PathBuf,
    pub out: PathBuf,
    pub clip: Option<String>,
    pub samples: u32,
    pub blender: Option<String>,
}

#[derive(Deserialize)]
pub struct Layer {
    pub layer: String,
    pub crossings: usize,
    pub new_crossings: usize,
    pub unclassified_crossings: usize,
}

#[derive(Deserialize)]
pub struct Pose {
    pub frame: Option<f64>,
    pub layers: Vec<Layer>,
    pub crossings: usize,
    pub new_crossings: usize,
}

#[derive(Deserialize)]
pub struct Report {
    pub available_clips: Vec<String>,
    pub poses: Vec<Pose>,
    overlay_pose: usize,
}

impl Report {
    pub fn overlay_pose(&self) -> &Pose {
        &self.poses[self.overlay_pose]
    }
}

pub struct Review {
    pub report: Report,
    pub overlay: RgbaImage,
}

impl Job {
    pub fn from_args(scene: PathBuf, out: PathBuf, args: &Args) -> Result<Self, String> {
        let setting = |flag| {
            let value = args.opt(flag).filter(|value| !value.starts_with("--"));
            if value.is_none() && args.flag(flag) {
                Err(format!("{flag} needs a value"))
            } else {
                Ok(value)
            }
        };
        Ok(Self {
            scene,
            out,
            clip: setting("--clip")?.map(str::to_owned),
            samples: setting("--samples")?
                .map(str::parse)
                .transpose()
                .map_err(|_| "Use --samples 2..24")?
                .unwrap_or(DEFAULT_SAMPLES),
            blender: setting("--blender")?.map(str::to_owned),
        })
    }

    pub fn check(&self) -> Result<Review, String> {
        if !self.scene.is_file() {
            return Err(format!("{} is not a Blender file", self.scene.display()));
        }
        if !SAMPLE_RANGE.contains(&self.samples) {
            return Err("Sample count must be between 2 and 24".into());
        }
        let scene = std::path::absolute(&self.scene).map_err(|err| err.to_string())?;
        let out = crate::project::get().ensure_not_game(&self.out)?;
        output::check_new(&out)?;
        let parent = out
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let stage =
            tempfile::tempdir_in(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        let generated = stage.path().join("review");
        let mut command = Command::new(relayoutjob::find_blender(self.blender.as_deref())?);
        command
            .args([
                "-b",
                "--factory-startup",
                "--disable-autoexec",
                "--python-exit-code",
                "1",
                "--python",
            ])
            .arg(relayoutjob::tool_script("character_layer_check.py"))
            .arg("--")
            .arg(scene)
            .arg("--out-dir")
            .arg(&generated)
            .args(["--samples", &self.samples.to_string()]);
        if let Some(clip) = &self.clip {
            command.arg(format!("--clip={clip}"));
        }
        let (status, message) = reviewjob::run_command(command)?;
        if !status.success() {
            return Err(if message.is_empty() {
                format!("Blender stopped ({status})")
            } else {
                message
            });
        }
        let report_path = generated.join("layer-check.json");
        let report_bytes =
            std::fs::read(&report_path).map_err(|err| format!("Layer report: {err}"))?;
        let report: Report =
            serde_json::from_slice(&report_bytes).map_err(|err| format!("Layer report: {err}"))?;
        if report.poses.first().is_none_or(|pose| pose.frame.is_some())
            || report.overlay_pose >= report.poses.len()
        {
            return Err("Blender returned an incomplete layer report".into());
        }
        let overlay_bytes = std::fs::read(generated.join("crossings.png"))
            .map_err(|err| format!("Crossing overlay: {err}"))?;
        let overlay = image::load_from_memory_with_format(&overlay_bytes, image::ImageFormat::Png)
            .map_err(|err| format!("Crossing overlay: {err}"))?
            .into_rgba8();
        std::fs::create_dir(&out).map_err(|err| format!("{}: {err}", out.display()))?;
        output::write_new(
            &out.join("crossings.png"),
            overlay_bytes.as_slice(),
            overlay_bytes.len() as u64,
        )?;
        output::write_new(
            &out.join("layer-check.json"),
            report_bytes.as_slice(),
            report_bytes.len() as u64,
        )?;
        Ok(Review { report, overlay })
    }
}

pub fn run(args: &Args) -> Result<(), String> {
    if args.flag("--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let [scene]: [PathBuf; 1] = args.positionals().try_into().map_err(|_| USAGE)?;
    let out = args
        .opt("--out-dir")
        .filter(|value| !value.starts_with("--"))
        .ok_or("--out-dir NEW is required")?;
    let job = Job::from_args(scene, out.into(), args)?;
    let result = job.check()?;
    let rest = &result.report.poses[0];
    println!(
        "Rest crossings: {}. Peak new crossings per sample: {}. Review saved to {out}",
        rest.crossings,
        result.report.overlay_pose().new_crossings,
    );
    Ok(())
}
