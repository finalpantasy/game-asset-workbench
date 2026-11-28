//! Exercise save boundaries without touching a real game installation.
#[allow(dead_code)]
#[path = "../src/project.rs"]
mod project;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("gaw-guard-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&p).unwrap(); Self(p)
    }
}
impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[test]
fn saves_reject_existing_files_wrong_extensions_and_sibling_prefixes() {
    let temp = Temp::new();
    let root = temp.0.join("project"); std::fs::create_dir(&root).unwrap();
    let p = project::Project::load(&root).unwrap();
    assert!(p.check_new_glb(&root.join("new.glb"), true).is_ok());
    std::fs::write(root.join("old.glb"), b"only copy").unwrap();
    assert!(p.check_new_glb(&root.join("old.glb"), true).is_err());
    assert!(p.check_new_glb(&root.join("wrong.png"), true).is_err());
    let sibling = temp.0.join("project-other"); std::fs::create_dir(&sibling).unwrap();
    assert!(p.check_new_glb(&sibling.join("new.glb"), true).is_err());
    assert!(p.check_new_glb(&root.join("../escaped.glb"), true).is_err());
    assert!(p.check_new_glb(&root.join("missing/new.glb"), true).is_err());
    assert_eq!(std::fs::read(root.join("old.glb")).unwrap(), b"only copy");
}

#[test]
fn configured_game_blocks_direct_paths_and_parent_traversal_but_allows_modding() {
    let temp = Temp::new();
    let root = temp.0.join("project"); let game = temp.0.join("game");
    for p in [&root, &game, &game.join("Modding")] { std::fs::create_dir_all(p).unwrap(); }
    let config = serde_json::json!({"game_root":game});
    std::fs::write(root.join("gaw-project.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    let p = project::Project::load(&root).unwrap();
    assert!(p.check_new_glb(&game.join("new.glb"), false).is_err());
    assert!(p.check_new_glb(&game.join("Modding/../new.glb"), false).is_err());
    assert!(p.check_new_glb(&game.join("Modding/new.glb"), false).is_ok());
    std::fs::write(game.join("gaw-project.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    assert!(project::Project::load(&game).is_err());
}

#[test]
fn detectable_ffix_install_is_protected_without_configuration() {
    let temp = Temp::new();
    let game = temp.0.join("game");
    std::fs::create_dir_all(game.join("x64")).unwrap();
    std::fs::create_dir(game.join("Modding")).unwrap();
    std::fs::write(game.join("x64/FF9.exe"), []).unwrap();
    let project = project::Project::load(&temp.0).unwrap();
    assert!(project.ensure_not_game(&game.join("new.glb")).is_err());
    assert!(project.ensure_not_game(&game.join("Modding/new.glb")).is_ok());
    assert!(project::Project::load(&game).is_err());
}

#[test]
fn directory_alias_cannot_escape_the_project() {
    let temp = Temp::new();
    let root = temp.0.join("project"); let outside = temp.0.join("outside");
    std::fs::create_dir(&root).unwrap(); std::fs::create_dir(&outside).unwrap();
    let alias = root.join("alias");
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd").args(["/c", "mklink", "/J"])
            .arg(&alias).arg(&outside).output().unwrap();
        assert!(out.status.success(), "junction: {}", String::from_utf8_lossy(&out.stderr));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &alias).unwrap();
    let p = project::Project::load(&root).unwrap();
    assert!(p.check_new_glb(&alias.join("new.glb"), true).is_err());
}
