use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn gaw(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap()
}

fn model(path: &Path) {
    let mut doc = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#.to_vec();
    doc.resize(doc.len().next_multiple_of(4), b' ');
    let mut glb = b"glTF".to_vec();
    for n in [2, 28 + doc.len() as u32 + 36, doc.len() as u32, 0x4e4f534a] {
        glb.extend(n.to_le_bytes());
    }
    glb.extend(doc);
    glb.extend(36u32.to_le_bytes());
    glb.extend(0x004e4942u32.to_le_bytes());
    for v in [-1.0f32, -1.0, 0.0, 1.0, -1.0, 0.0, 0.0, 1.0, 0.0] {
        glb.extend(v.to_le_bytes());
    }
    fs::write(path, glb).unwrap();
}

#[test]
fn single_panel_matches_the_model_half_of_a_normal_render() {
    let dir = tempfile::tempdir().unwrap();
    model(&dir.path().join("triangle.glb"));
    let common = ["render", "triangle.glb", "--size", "64", "--out"];
    for (filename, flags) in [("both.png", &[][..]), ("one.png", &["--model-only"][..])] {
        let args = [common.as_slice(), &[filename], flags].concat();
        let out = gaw(&args, dir.path());
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let both = image::open(dir.path().join("both.png")).unwrap().to_rgba8();
    let one = image::open(dir.path().join("one.png")).unwrap().to_rgba8();
    assert_eq!(both.dimensions(), (128, 64));
    assert_eq!(one.dimensions(), (64, 64));
    assert_eq!(
        one,
        image::imageops::crop_imm(&both, 0, 0, 64, 64).to_image()
    );
    assert!(one.pixels().any(|p| p.0 != [40, 44, 52, 255]));
}

#[test]
#[ignore = "requires Python 3 with Pillow 10.1 or newer"]
fn contact_sheet_keeps_a_failed_slot_and_refuses_existing_output() {
    let dir = tempfile::tempdir().unwrap();
    model(&dir.path().join("triangle.glb"));
    fs::write(dir.path().join("broken.glb"), b"incomplete").unwrap();
    let args = ["contact-sheet", ".", "--out-dir", "review", "--json"];
    let out = gaw(&args, dir.path());
    assert_eq!(out.status.code(), Some(1));
    let manifest: Value =
        serde_json::from_slice(&out.stdout).expect("partial-success JSON manifest");
    assert_eq!(manifest["models"][0]["status"], "inventory_error");
    assert_eq!(manifest["models"][1]["status"], "rendered");
    assert_eq!(manifest["models"][1]["path"], "triangle.glb");
    let sheet = image::open(dir.path().join("review/sheet-001.png")).unwrap();
    assert_eq!((sheet.width(), sheet.height()), (480, 282));
    let saved = fs::read(dir.path().join("review/manifest.json")).unwrap();
    assert_eq!(manifest, serde_json::from_slice::<Value>(&saved).unwrap());
    let again = gaw(&args, dir.path());
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("choose a new output directory"));
    assert_eq!(
        fs::read(dir.path().join("review/manifest.json")).unwrap(),
        saved
    );
}

#[test]
fn scene_without_meshes_returns_a_render_error() {
    let dir = tempfile::tempdir().unwrap();
    let json = br#"{"asset":{"version":"2.0"}} "#;
    let mut glb = b"glTF".to_vec();
    for n in [2, 20 + json.len() as u32, json.len() as u32, 0x4e4f534a] {
        glb.extend(n.to_le_bytes());
    }
    glb.extend(json);
    fs::write(dir.path().join("empty.glb"), glb).unwrap();
    let out = gaw(&["render", "empty.glb", "--out", "empty.png"], dir.path());
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no mesh primitives"));
    assert!(!dir.path().join("empty.png").exists());
}
