use crate::{doc::Doc, viewscmd::SavedView};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Check {
    Missing(String),
    Passed(String),
    Failed(String),
}

pub struct Review {
    pub base: Arc<Doc>,
    pub candidate: Arc<Doc>,
    pub locks: Check,
    pub views: Vec<SavedView>,
    pub export: Option<Result<ExportReview, String>>,
    pub deform: Option<Result<DeformReview, String>>,
}

pub struct ExportReview {
    pub directory: PathBuf,
    pub views: usize,
    pub worst_fraction: f64,
}

pub struct DeformReview {
    pub report: PathBuf,
    pub passed: bool,
    pub poses: u64,
    pub findings: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Deform,
    Export,
}

pub enum Outcome {
    Deform(Result<DeformReview, String>),
    Export(Result<ExportReview, String>),
}

impl Task {
    pub fn run(self, base: &Doc, candidate: &Doc, directory: &Path) -> Outcome {
        match self {
            Self::Deform => Outcome::Deform(run_deform(base, candidate, directory)),
            Self::Export => Outcome::Export(run_export(candidate, directory)),
        }
    }

    pub fn interrupted(self) -> Outcome {
        let error = "The review worker stopped.".to_owned();
        match self {
            Self::Deform => Outcome::Deform(Err(error)),
            Self::Export => Outcome::Export(Err(error)),
        }
    }
}

impl Review {
    pub fn new(base: Arc<Doc>, candidate: Arc<Doc>) -> Self {
        let locks = lock_review(&base, &candidate);
        let views = crate::viewscmd::load_views(&crate::viewscmd::views_file());
        Self { base, candidate, locks, views, export: None, deform: None }
    }

    pub fn matches(&self, base: &Arc<Doc>, candidate: &Arc<Doc>) -> bool {
        Arc::ptr_eq(&self.base, base) && Arc::ptr_eq(&self.candidate, candidate)
    }

    pub fn refresh_marks(&mut self) {
        self.locks = lock_review(&self.base, &self.candidate);
        self.views = crate::viewscmd::load_views(&crate::viewscmd::views_file());
    }
}

fn lock_review(base: &Doc, candidate: &Doc) -> Check {
    let Ok(base_path) = base.path.canonicalize() else {
        return Check::Missing("Open the original again before checking locks.".into());
    };
    for directory in crate::requestcmd::list_dirs(&crate::project::get().requests) {
        let Ok(request) = crate::requestcmd::read_req(&directory) else { continue };
        let Some(source) = request["source"]["file"].as_str() else { continue };
        if Path::new(source).canonicalize().ok().as_ref() != Some(&base_path) {
            continue;
        }
        let name = directory.file_name().unwrap_or(directory.as_os_str()).to_string_lossy();
        if request["locked"]["places"].as_array().is_some_and(Vec::is_empty) {
            return Check::Missing(format!("{name} has no locks. Lock a point in Mark & Fix and save the request."));
        }
        if let Err(error) = crate::viewscmd::lock_count(&request, &base.model) {
            return Check::Failed(format!("{name}: locks do not match the original: {error}"));
        }
        return match crate::viewscmd::lock_count(&request, &candidate.model) {
            Ok(count) => Check::Passed(format!("{count} locked places held · {name}")),
            Err(error) => Check::Failed(format!("{name}: {error}")),
        };
    }
    Check::Missing("Open the original in Mark & Fix, lock points, and save a request.".into())
}

struct ReviewInput {
    path: PathBuf,
    snapshot: Vec<u8>,
}

impl ReviewInput {
    fn open(doc: &Doc) -> Result<Self, String> {
        let input = Self {
            path: doc.path.canonicalize().map_err(|error| error.to_string())?,
            snapshot: doc.model.glb.to_bytes(),
        };
        input.check()?;
        Ok(input)
    }

    fn check(&self) -> Result<(), String> {
        if std::fs::read(&self.path).is_ok_and(|bytes| bytes == self.snapshot) {
            Ok(())
        } else {
            Err(format!("{} changed on disk. Reopen it before running another review.", self.path.display()))
        }
    }
}

fn command(name: &str, input: &ReviewInput) -> Result<Command, String> {
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    command.arg("--project").arg(&crate::project::get().root).arg(name).arg(&input.path);
    Ok(command)
}

pub(crate) fn run_command(mut command: Command) -> Result<(ExitStatus, String), String> {
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_4000 | 0x0800_0000);
    }
    let mut child = command.spawn().map_err(|error| format!("Start review: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(420);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let output = child.wait_with_output().map_err(|error| error.to_string())?;
                return Ok((output.status, String::from_utf8_lossy(&output.stderr).trim().to_owned()));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().map_or_else(|| "Review stopped after seven minutes.".into(), |error| error.to_string()));
            }
        }
    }
}

fn report(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("Review report: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("Review report: {error}"))
}

fn run_deform(base: &Doc, candidate: &Doc, directory: &Path) -> Result<DeformReview, String> {
    let original = ReviewInput::open(base)?;
    let input = ReviewInput::open(candidate)?;
    let directory = crate::relayoutjob::check_dir(directory)?;
    let mut command = command("deform-check", &input)?;
    command.arg("--out-dir").arg(&directory).arg("--ref").arg(&original.path);
    let (status, message) = run_command(command)?;
    let path = directory.join("deform.json");
    if !status.success() && !(status.code() == Some(1) && path.is_file()) {
        return Err(if message.is_empty() { format!("Deformation check stopped ({status}).") } else { message });
    }
    original.check()?;
    input.check()?;
    let report = report(&path)?;
    let passed = report["pass"].as_bool().filter(|pass| *pass == status.success())
        .ok_or("Deformation check did not return a verdict.")?;
    let poses = report["frames"]["posed"].as_u64().ok_or("Deformation check did not report its poses.")?;
    let findings = report["measures"].as_array().ok_or("Deformation check did not report measurements.")?
        .iter().filter(|measure| measure["pass"].as_bool() == Some(false))
        .filter_map(|measure| measure["kind"].as_str().map(str::to_owned)).collect();
    Ok(DeformReview { report: path, passed, poses, findings })
}

fn run_export(candidate: &Doc, directory: &Path) -> Result<ExportReview, String> {
    let input = ReviewInput::open(candidate)?;
    let out = crate::relayoutjob::check_dir(directory)?;
    let mut command = command("fbx", &input)?;
    command.arg("--out").arg(&out).args(["--keep-overlays", "--readback"]);
    let (status, message) = run_command(command)?;
    if !status.success() {
        return Err(if message.is_empty() { format!("FBX readback failed ({status}).") }
                   else { format!("FBX readback failed: {message}") });
    }
    input.check()?;
    let report = report(&out.join("readback/readback.json"))?;
    let views = report["views"].as_array().filter(|rows| rows.len() >= 3).ok_or("FBX readback did not report all rest views")?.len();
    let worst_fraction = report["worst_fraction"].as_f64().filter(|value| (0.0..=0.001).contains(value))
        .ok_or("FBX readback did not pass the pixel difference limit")?;
    Ok(ExportReview { directory: out, views, worst_fraction })
}
