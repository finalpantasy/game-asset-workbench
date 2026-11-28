use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("gaw-save-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&p).unwrap(); Self(p)
    }
}
impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
fn minimal_glb() -> Vec<u8> {
    let mut json = br#"{"asset":{"version":"2.0"}}"#.to_vec();
    while json.len() % 4 != 0 { json.push(b' '); }
    let mut bytes = b"glTF".to_vec();
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(&((20 + json.len()) as u32).to_le_bytes());
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0x4e4f534au32.to_le_bytes());
    bytes.extend(json); bytes
}
#[test]
fn roundtrip_never_replaces_an_existing_output() {
    let dir = Temp::new();
    let input = dir.0.join("input.glb"); let output = dir.0.join("only-copy.glb");
    std::fs::write(&input, minimal_glb()).unwrap();
    std::fs::write(&output, b"irreplaceable").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gaw")).env_remove("GAW_PROJECT")
        .arg("roundtrip").arg(&input).arg("--project").arg(&dir.0).arg("--out").arg(&output).output().unwrap();
    assert!(!out.status.success(), "existing output was accepted");
    assert_eq!(std::fs::read(&output).unwrap(), b"irreplaceable");
}
#[test]
fn roundtrip_writes_a_new_file_and_preserves_input() {
    let dir = Temp::new();
    let input = dir.0.join("input.glb"); let output = dir.0.join("new.glb");
    let bytes = minimal_glb(); std::fs::write(&input, &bytes).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gaw")).env_remove("GAW_PROJECT")
        .arg("roundtrip").arg(&input).arg("--project").arg(&dir.0).arg("--out").arg(&output).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(&input).unwrap(), bytes);
    assert_eq!(std::fs::read(&output).unwrap(), bytes);
}

#[test]
fn rendering_saved_views_does_not_replace_or_partially_write_outputs() {
    let dir = Temp::new();
    std::fs::write(dir.0.join("model.glb"), minimal_glb()).unwrap();
    std::fs::create_dir(dir.0.join("views")).unwrap();
    std::fs::create_dir(dir.0.join("output")).unwrap();
    let view_file = dir.0.join("views/saved-views.json");
    let view = |name| serde_json::json!({
        "name":name,"yaw_deg":0,"pitch_deg":0,"dist":5,"target":[0,0,0],"fov_y_deg":45
    });
    let run = || Command::new(env!("CARGO_BIN_EXE_gaw")).current_dir(&dir.0)
        .args(["--project", ".", "views", "render", "model.glb", "--out-dir", "output", "--size", "64,64"])
        .output().unwrap();
    std::fs::write(&view_file, serde_json::json!({"views":[view("First"),view("Old")]}).to_string()).unwrap();
    let old = dir.0.join("output/Old.png");
    std::fs::write(&old, b"irreplaceable").unwrap();
    assert!(!run().status.success());
    assert_eq!(std::fs::read(&old).unwrap(), b"irreplaceable");
    assert!(!dir.0.join("output/First.png").exists());

    std::fs::write(&view_file, serde_json::json!({"views":[view("New View"),view("New-View")]}).to_string()).unwrap();
    assert!(!run().status.success());
    assert!(!dir.0.join("output/New-View.png").exists());

    std::fs::write(&view_file, serde_json::json!({"views":[view("First")]}).to_string()).unwrap();
    let result = run();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(image::image_dimensions(dir.0.join("output/First.png")).unwrap(), (64,64));
}

#[test]
fn texture_shipping_requires_force_to_replace_an_existing_report() {
    let dir = Temp::new();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([30,60,90,255])).save(dir.0.join("tile.png")).unwrap();
    std::fs::create_dir(dir.0.join("output")).unwrap();
    let report = dir.0.join("output/ship-report.json");
    std::fs::write(&report, b"irreplaceable").unwrap();
    let run = |force| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gaw"));
        command.current_dir(&dir.0).args(["--project", ".", "ship", "tile.png", "--out-dir", "output"]);
        if force {
            command.arg("--force");
        }
        command.output().unwrap()
    };
    assert!(!run(false).status.success());
    assert_eq!(std::fs::read(&report).unwrap(), b"irreplaceable");
    assert!(!dir.0.join("output/tile.png").exists());
    let result = run(true);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&report).unwrap()).is_ok());
}

#[test]
fn forced_texture_shipping_replaces_a_hard_link_without_editing_its_source() {
    let dir = Temp::new();
    let source = dir.0.join("tile.png");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([30,60,90,255])).save(&source).unwrap();
    let original = std::fs::read(&source).unwrap();
    std::fs::create_dir(dir.0.join("output")).unwrap();
    let output = dir.0.join("output/tile.png");
    std::fs::hard_link(&source, &output).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_gaw")).current_dir(&dir.0)
        .args(["--project", ".", "ship", "tile.png", "--out-dir", "output", "--force"]).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(std::fs::read(&source).unwrap(), original);
    assert_ne!(std::fs::read(&output).unwrap(), original);
}

#[test]
fn paint_edits_refuse_existing_glbs_and_sidecars() {
    let dir = Temp::new();
    std::fs::write(dir.0.join("model.glb"), minimal_glb()).unwrap();
    let run = |subcommand, output| Command::new(env!("CARGO_BIN_EXE_gaw")).current_dir(&dir.0)
        .args(["--project", ".", subcommand, "model.glb", "--out", output]).output().unwrap();
    let edited = dir.0.join("edited.glb");
    std::fs::write(&edited, b"irreplaceable").unwrap();
    for command in ["line-repaint", "paint-fix", "strap-rebuild"] {
        let result = run(command, "edited.glb");
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("already exists"));
        assert_eq!(std::fs::read(&edited).unwrap(), b"irreplaceable");
    }
    std::fs::write(dir.0.join("new.json"), b"previous review").unwrap();
    let result = run("paint-fix", "new.glb");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("new.json already exists"));
    assert!(!dir.0.join("new.glb").exists());
}
