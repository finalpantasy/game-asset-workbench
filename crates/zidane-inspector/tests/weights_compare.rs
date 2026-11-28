use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

type Slots = [[u8; 4]; 3];

const JOINTS: Slots = [[0, 1, 0, 0]; 3];
const PRIMARY: Slots = [[192, 0, 0, 0], [192, 63, 0, 0], [255, 0, 0, 0]];
const SECONDARY: Slots = [[0, 63, 0, 0], [0; 4], [0; 4]];

fn fixture(
    path: &Path,
    palette: [usize; 2],
    primary: (Slots, Slots),
    secondary: Option<(Slots, Option<Slots>)>,
) {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut add = |bytes: &[u8]| {
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len()}));
        bin.extend_from_slice(bytes);
        let index = views.len() - 1;
        bin.resize(bin.len().next_multiple_of(4), 0);
        index
    };
    let positions: Vec<u8> = [0_f32, 0., 0., 1., 0., 0., 0., 1., 0.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let mut accessors = vec![
        json!({"bufferView":add(&positions),"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[1,1,0]}),
    ];
    let mut attrs = json!({"POSITION":0});
    let mut add_weights = |set: usize, joints: Slots, weights: Option<Slots>| {
        attrs[format!("JOINTS_{set}")] = json!(accessors.len());
        accessors.push(json!({"bufferView":add(joints.as_flattened()),"componentType":5121,"type":"VEC4","count":3}));
        if let Some(weights) = weights {
            attrs[format!("WEIGHTS_{set}")] = json!(accessors.len());
            accessors.push(json!({"bufferView":add(weights.as_flattened()),"componentType":5121,"type":"VEC4","count":3,"normalized":true}));
        }
    };
    add_weights(0, primary.0, Some(primary.1));
    if let Some((joints, weights)) = secondary {
        add_weights(1, joints, weights);
    }
    let doc = json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}], "bufferViews":views, "accessors":accessors,
        "meshes":[{"name":"Triangle","primitives":[{"attributes":attrs}]}],
        "nodes":[{"name":"root","children":[1]},{"name":"tip"},{"mesh":0,"skin":0}],
        "skins":[{"joints":palette}], "scenes":[{"nodes":[0,2]}], "scene":0
    });
    let mut text = serde_json::to_vec(&doc).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let model = Glb {
        version: 2,
        json: doc,
        chunks: vec![
            Chunk {
                kind: CHUNK_JSON,
                data: text,
            },
            Chunk {
                kind: CHUNK_BIN,
                data: bin,
            },
        ],
    };
    fs::write(path, model.to_bytes()).unwrap();
}

fn compare(dir: &Path, b: &str, checks: &str, code: i32) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args([
            "compare",
            "source.glb",
            b,
            "--parts",
            "absent",
            "--fail-on",
            checks,
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(code), "{result:?}");
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn reports_secondary_weight_edits_without_flagging_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fixture(
        &path.join("source.glb"),
        [0, 1],
        (JOINTS, PRIMARY),
        Some((JOINTS, Some(SECONDARY))),
    );
    let mut secondary = SECONDARY;
    secondary[0] = [32, 31, 0, 0];
    fixture(
        &path.join("edited.glb"),
        [0, 1],
        (JOINTS, PRIMARY),
        Some((JOINTS, Some(secondary))),
    );
    let report = compare(path, "edited.glb", "weights", 2);
    let mesh = &report["meshes"][0];
    assert_eq!(mesh["status"], "same");
    assert_eq!(mesh["geometry_triangles_b"], 0);
    assert_eq!(mesh["weights"]["status"], "changed");
    assert_eq!(mesh["weights"]["first_vertex"], 0);
    assert_eq!(mesh["weights"]["changed_vertices"], 1);
    assert!((mesh["weights"]["max_delta"].as_f64().unwrap() - 32.0 / 255.0).abs() < 1e-12);
    compare(path, "edited.glb", "meshes", 0);
}

#[test]
fn matches_reordered_palette_and_lanes_and_repacked_sets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fixture(
        &path.join("source.glb"),
        [0, 1],
        (JOINTS, PRIMARY),
        Some((JOINTS, Some(SECONDARY))),
    );
    // Reverse the joint table and change the lane and set layout while preserving each joint's weight.
    let joint_slots = [[0, 1, 1, 0], [0, 1, 0, 0], [1, 0, 0, 0]];
    let weights = [[63, 160, 32, 0], [63, 192, 0, 0], [255, 0, 0, 0]];
    fixture(
        &path.join("packed.glb"),
        [1, 0],
        (joint_slots, weights),
        None,
    );
    let report = compare(path, "packed.glb", "weights", 0);
    assert_eq!(report["meshes"][0]["weights"]["changed_vertices"], 0);
}

#[test]
fn incomplete_extra_weight_set_is_unverified() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fixture(
        &path.join("source.glb"),
        [0, 1],
        (JOINTS, PRIMARY),
        Some((JOINTS, Some(SECONDARY))),
    );
    fixture(
        &path.join("missing.glb"),
        [0, 1],
        (JOINTS, PRIMARY),
        Some((JOINTS, None)),
    );
    let report = compare(path, "missing.glb", "weights", 1);
    assert_eq!(report["meshes"][0]["weights"]["status"], "unverified");
    assert!(report["check"]["sections"][0]["issues"][0]
        .as_str()
        .unwrap()
        .contains("WEIGHTS_1"));
}
