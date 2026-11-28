use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command;

fn sample(path: &Path) {
    let mut metadata = serde_json::to_vec(&json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":72}],
        "bufferViews":[{"buffer":0,"byteLength":72}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":6,"type":"VEC3","min":[0,0,0],"max":[0,0,0]}],
        "meshes":[{"primitives":[
            {"attributes":{"POSITION":0}},
            {"mode":5,"attributes":{"POSITION":0}},
            {"mode":6,"attributes":{"POSITION":0}},
            {"mode":1,"attributes":{"POSITION":0}}
        ]}]
    })).unwrap();
    metadata.resize(metadata.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    for word in [
        2,
        (28 + metadata.len() + 72) as u32,
        metadata.len() as u32,
        0x4e4f534a,
    ] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(metadata);
    bytes.extend(72u32.to_le_bytes());
    bytes.extend(0x004e4942u32.to_le_bytes());
    bytes.extend([0; 72]);
    fs::write(path, bytes).unwrap();
}

fn scan(root: &Path, options: &[&str], expected: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .args(["inventory", "--json"])
        .arg(root)
        .args(options)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn folder_report_keeps_good_rows_and_reports_nested_errors() {
    let dir = tempfile::Builder::new()
        .prefix("gaw inventory ")
        .tempdir()
        .unwrap();
    let root = dir.path();
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    sample(&root.join("top.GLB"));
    assert!(scan(&nested, &[], 0)["files"]
        .as_array()
        .unwrap()
        .is_empty());
    sample(&nested.join("copy.glb"));
    fs::write(nested.join("bad.glb"), b"incomplete").unwrap();
    fs::write(nested.join("ignore.txt"), b"ignore").unwrap();
    let full = scan(root, &[], 1);
    assert_eq!(full["errors"].as_array().unwrap().len(), 1);
    assert!(full["errors"][0]["path"]
        .as_str()
        .unwrap()
        .ends_with("bad.glb"));
    assert_eq!(full["files"].as_array().unwrap().len(), 2);
    assert_eq!(full["files"][1]["path"], "top.GLB");
    assert_eq!(full["files"][1]["triangles"], 10);
    assert_eq!(full["files"][1]["primitives"], 4);
    let flat = scan(root, &["--flat"], 0);
    assert_eq!(
        flat["files"].as_array().unwrap(),
        &[full["files"][1].clone()]
    );
    assert!(flat["errors"].as_array().unwrap().is_empty());
}

#[test]
fn incomplete_bin_data_is_reported_even_when_chunk_sizes_match_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("short-bin.glb");
    sample(&path);
    let mut data = fs::read(&path).unwrap();
    let bin_offset = 20 + u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    data.truncate(data.len() - 4);
    let length = data.len() as u32;
    data[8..12].copy_from_slice(&length.to_le_bytes());
    data[bin_offset..bin_offset + 4].copy_from_slice(&68u32.to_le_bytes());
    fs::write(&path, data).unwrap();
    let report = scan(dir.path(), &[], 1);
    assert!(report["files"].as_array().unwrap().is_empty());
    assert!(report["errors"][0]["error"]
        .as_str()
        .unwrap()
        .contains("buffer 0 declares 72 bytes"));
}
