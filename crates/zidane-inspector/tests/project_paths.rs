//! Public project commands must work without this machine's private directories.
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("gaw-project-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gaw"));
        cmd.env_remove("GAW_PROJECT").args(["--project", self.0.to_str().unwrap()]);
        cmd
    }
}
impl Drop for Temp {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

#[test]
fn relative_paths_are_resolved_from_project_not_working_directory() {
    let dir = Temp::new();
    std::fs::write(dir.0.join("gaw-project.json"), r#"{"stock":"models/hero.glb","parts":"maps","goldens":"approved"}"#).unwrap();
    let out = dir.command().args(["project", "--json"]).current_dir(std::env::temp_dir()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(PathBuf::from(j["stock"].as_str().unwrap()), dir.0.canonicalize().unwrap().join("models/hero.glb"));
    assert_eq!(PathBuf::from(j["requests"].as_str().unwrap()), dir.0.canonicalize().unwrap().join("requests"));
    assert_eq!(PathBuf::from(j["goldens"].as_str().unwrap()), dir.0.canonicalize().unwrap().join("approved"));
    assert!(!dir.0.join("requests").exists(), "Inspection must not create output folders");
}

#[test]
fn explicit_project_overrides_inherited_project() {
    let first = Temp::new();
    let second = Temp::new();
    let out = first.command().env("GAW_PROJECT", &second.0).args(["project", "--json"]).output().unwrap();
    assert!(out.status.success());
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(PathBuf::from(j["root"].as_str().unwrap()), first.0.canonicalize().unwrap());
}

#[test]
fn invalid_configuration_fails_instead_of_using_local_paths() {
    let dir = Temp::new();
    for config in ["{", "[]", r#"{"stok":"x"}"#, r#"{"stock":12}"#, r#"{"parts":""}"#] {
        std::fs::write(dir.0.join("gaw-project.json"), config).unwrap();
        let out = dir.command().arg("project").output().unwrap();
        assert!(!out.status.success(), "accepted {config}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("gaw-project.json"));
    }
}

#[test]
fn project_environment_and_equals_syntax_resolve_the_same_paths() {
    let dir = Temp::new();
    let env = Command::new(env!("CARGO_BIN_EXE_gaw")).env("GAW_PROJECT", &dir.0).arg("project").output().unwrap();
    let flag = Command::new(env!("CARGO_BIN_EXE_gaw")).env_remove("GAW_PROJECT")
        .arg("project").arg(format!("--project={}", dir.0.display())).output().unwrap();
    assert!(env.status.success() && flag.status.success());
    assert_eq!(env.stdout, flag.stdout);
}

#[test]
fn missing_or_duplicate_project_values_fail_without_opening_a_window() {
    let dir = Temp::new();
    for extra in [vec!["--project"], vec!["--project="]] {
        let out = dir.command().arg("project").args(extra).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("--project"));
    }
}

#[test]
fn request_and_view_listing_stay_inside_selected_project() {
    let dir = Temp::new();
    let out = dir.command().args(["requests", "--json"]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(), serde_json::json!([]));
    let out = dir.command().args(["views", "--json"]).output().unwrap();
    assert!(out.status.success());
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(PathBuf::from(j["file"].as_str().unwrap()), dir.0.canonicalize().unwrap().join("views/saved-views.json"));
}
