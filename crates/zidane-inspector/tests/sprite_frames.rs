use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .arg("sprite-frames")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn manifest() -> Value {
    json!({"output":"sheet.png","clip":"walk","width":4,"height":2,"duration_seconds":0.5,"frame_duration_seconds":0.25,
        "frames":[{"index":0,"rect":[0,0,2,2],"time_seconds":0},{"index":1,"rect":[2,0,2,2],"time_seconds":0.25}]})
}

#[test]
fn combines_animations_preserving_regions_rates_and_reusing_the_texture() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("art")).unwrap();
    fs::create_dir(dir.join("anim")).unwrap();
    image::RgbaImage::new(4, 2)
        .save(dir.join("art/sheet.png"))
        .unwrap();
    let mut m = manifest();
    // The JSON and PNG were moved from their recorded export folder.
    m["output"] = json!("missing/sheet.png");
    fs::write(dir.join("art/walk.json"), m.to_string()).unwrap();
    m["clip"] = json!("idle \"pose\"");
    m["duration_seconds"] = json!(1.);
    m["frame_duration_seconds"] = json!(0.5);
    m["frames"][1]["time_seconds"] = json!(0.5);
    let mut wide = vec![0xff, 0xfe];
    wide.extend(m.to_string().encode_utf16().flat_map(u16::to_le_bytes));
    fs::write(dir.join("art/idle.json"), wide).unwrap();
    let args = [
        "art/walk.json",
        "art/idle.json",
        "--out",
        "anim/hero.tres",
        "--json",
    ];
    let ok = run(dir, &args);
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let report: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(report["textures"], json!(["../art/sheet.png"]));
    assert_eq!(report["animations"][0]["fps"], 4.);
    assert_eq!(report["animations"][1]["fps"], 2.);
    let out = dir.join("anim/hero.tres");
    let before = fs::read_to_string(&out).unwrap();
    assert_eq!(before.matches("[ext_resource ").count(), 1);
    assert_eq!(before.matches("region = Rect2(2, 0, 2, 2)").count(), 2);
    assert!(!run(dir, &args).status.success());
    assert_eq!(before, fs::read_to_string(out).unwrap());
}

#[test]
fn rejects_bad_tiles_timing_duplicate_names_and_dimensions_before_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    image::RgbaImage::new(4, 2)
        .save(dir.join("sheet.png"))
        .unwrap();
    for (pointer, value, error) in [
        ("/width", json!(5), "declares"),
        ("/frames/0/rect", json!([3, 0, 2, 2]), "rectangle"),
        ("/frames/1/index", json!(0), "index or timestamp"),
        ("/frames/1/time_seconds", json!(0.1), "timestamp"),
        ("/duration_seconds", json!(1.5), "duration_seconds"),
        ("/frame_duration_seconds", json!(0.), "playback rate"),
        ("/output", json!("absent.png"), "absent.png"),
    ] {
        let mut m = manifest();
        *m.pointer_mut(pointer).unwrap() = value;
        fs::write(dir.join("bad.json"), m.to_string()).unwrap();
        let bad = run(dir, &["bad.json", "--out", "bad.tres"]);
        assert_eq!(bad.status.code(), Some(1));
        let err = String::from_utf8_lossy(&bad.stderr);
        assert!(err.contains("bad.json") && err.contains(error), "{err}");
        assert!(!dir.join("bad.tres").exists());
    }
    fs::write(dir.join("walk.json"), manifest().to_string()).unwrap();
    let dup = run(dir, &["walk.json", "walk.json", "--out", "bad.tres"]);
    assert!(String::from_utf8_lossy(&dup.stderr).contains("duplicate animation name"));
    assert!(!dir.join("bad.tres").exists());
}
