use crate::{doc::Doc, viewscmd::SavedView};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
}

pub struct ExportReview {
    pub directory: PathBuf,
    pub views: usize,
    pub worst_fraction: f64,
}

impl Review {
    pub fn new(base: Arc<Doc>, candidate: Arc<Doc>) -> Self {
        let locks = lock_review(&base, &candidate);
        let views = crate::viewscmd::load_views(&crate::viewscmd::views_file());
        Self { base, candidate, locks, views, export: None }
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

pub fn run_export(candidate: &Doc, directory: &Path) -> Result<ExportReview, String> {
    let input = candidate.path.canonicalize().map_err(|error| error.to_string())?;
    let snapshot = candidate.model.glb.to_bytes();
    let unchanged = || std::fs::read(&input).is_ok_and(|bytes| bytes == snapshot);
    if !unchanged() {
        return Err("The candidate file changed on disk. Reopen it before exporting.".into());
    }
    let out = crate::relayoutjob::check_dir(directory)?;
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    command.arg("fbx").arg(&input).arg("--out").arg(&out).args(["--keep-overlays", "--readback"])
        .stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_4000 | 0x0800_0000);
    }
    let mut child = command.spawn().map_err(|error| format!("Start FBX readback: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(420);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let output = child.wait_with_output().map_err(|error| error.to_string())?;
                    let message = String::from_utf8_lossy(&output.stderr);
                    return Err(if message.trim().is_empty() { format!("FBX readback failed ({status}).") }
                               else { format!("FBX readback failed: {}", message.trim()) });
                }
                break;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().map_or_else(|| "FBX readback stopped after seven minutes.".into(), |error| error.to_string()));
            }
        }
    }
    if !unchanged() {
        return Err("The candidate file changed during export. Reopen it and export to a new folder.".into());
    }
    let path = out.join("readback/readback.json");
    let report: Value = serde_json::from_slice(&std::fs::read(&path).map_err(|error| format!("Readback report: {error}"))?)
        .map_err(|error| format!("Readback report: {error}"))?;
    let views = report["views"].as_array().filter(|rows| rows.len() >= 3).ok_or("FBX readback did not report all rest views")?.len();
    let worst_fraction = report["worst_fraction"].as_f64().filter(|value| (0.0..=0.001).contains(value))
        .ok_or("FBX readback did not pass the pixel difference limit")?;
    Ok(ExportReview { directory: out, views, worst_fraction })
}
