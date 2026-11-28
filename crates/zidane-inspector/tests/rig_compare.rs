use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

fn fixture(path: &Path, edit: impl FnOnce(&mut Value, &mut Vec<u8>)) {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut add = |bytes: &[u8]| {
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len()}));
        bin.extend_from_slice(bytes);
    };
    let floats = |values: &[f32]| {
        values
            .iter()
            .copied()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    };
    add(&floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]));
    add(&[0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0]);
    add(&floats(&[
        0.5, 0.5, 0., 0., 0.5, 0.5, 0., 0., 0.5, 0.5, 0., 0.,
    ]));
    let identity = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    let mut inverse_tip = identity;
    inverse_tip[13] = -1.;
    add(&floats(&[identity, inverse_tip].concat()));
    let mut doc = json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}], "bufferViews":views,
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5121,"type":"VEC4","count":3},
            {"bufferView":2,"componentType":5126,"type":"VEC4","count":3},
            {"bufferView":3,"componentType":5126,"type":"MAT4","count":2}
        ],
        "meshes":[{"name":"Panel","primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}}]}],
        "nodes":[{"name":"Root","children":[1]},{"name":"Tip","translation":[0,1,0]},{"name":"Panel","mesh":0,"skin":0}],
        "skins":[{"name":"Body","joints":[0,1],"skeleton":0,"inverseBindMatrices":3},
                 {"name":"Spare","joints":[0,1],"skeleton":0,"inverseBindMatrices":3}],
        "scenes":[{"nodes":[0,2]}], "scene":0,
    });
    edit(&mut doc, &mut bin);
    let mut text = serde_json::to_vec(&doc).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let glb = Glb {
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
    fs::write(path, glb.to_bytes()).unwrap();
}

fn compare(dir: &Path, candidate: &str, sections: &str, code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args([
            "compare",
            "stock.glb",
            candidate,
            "--parts",
            "absent",
            "--json",
            "--fail-on",
            sections,
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn rig_check_finds_rest_parent_and_inverse_bind_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fixture(&path.join("stock.glb"), |_, _| {});
    fixture(&path.join("rest.glb"), |doc, _| {
        doc["nodes"][1]["translation"] = json!([0, 1.5, 0])
    });
    let rest = compare(path, "rest.glb", "rig", 2);
    assert_eq!(rest["joints_same"], true);
    assert_eq!(rest["meshes"][0]["weights"]["status"], "same");
    assert_eq!(
        rest["rig"]["skins"][0]["joints"],
        json!([
            {"name":"Tip","a_index":1,"b_index":1,"changes":["rest_transform"]}
        ])
    );
    compare(path, "rest.glb", "joints,weights", 0);

    fixture(&path.join("parent.glb"), |doc, _| {
        doc["nodes"][0].as_object_mut().unwrap().remove("children");
        doc["scenes"][0]["nodes"] = json!([0, 1, 2]);
    });
    assert_eq!(
        compare(path, "parent.glb", "rig", 2)["rig"]["skins"][0]["joints"][0]["changes"],
        json!(["parent"])
    );

    fixture(&path.join("bind.glb"), |doc, bin| {
        let at = doc["bufferViews"][3]["byteOffset"].as_u64().unwrap() as usize + (16 + 13) * 4;
        bin[at..at + 4].copy_from_slice(&(-1.25f32).to_le_bytes());
    });
    assert_eq!(
        compare(path, "bind.glb", "rig", 2)["rig"]["skins"][0]["joints"][0]["changes"],
        json!(["inverse_bind"])
    );
}

#[test]
fn rig_matches_reindexed_tables_and_detects_a_rebound_mesh() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fixture(&path.join("stock.glb"), |_, _| {});
    fixture(&path.join("reindexed.glb"), |doc, _| {
        doc["nodes"].as_array_mut().unwrap().swap(0, 1);
        doc["nodes"][1]["children"] = json!([0]);
        doc["nodes"][2]["skin"] = json!(1);
        doc["skins"].as_array_mut().unwrap().swap(0, 1);
        for skin in doc["skins"].as_array_mut().unwrap() {
            skin["joints"] = json!([1, 0]);
            skin["skeleton"] = json!(1);
        }
        doc["scenes"][0]["nodes"] = json!([1, 2]);
    });
    let same = compare(path, "reindexed.glb", "all", 0);
    assert_eq!(same["rig"]["skins"][0]["a_index"], 0);
    assert_eq!(same["rig"]["skins"][0]["b_index"], 1);
    assert_eq!(same["rig"]["status"], "same");

    fixture(&path.join("rebound.glb"), |doc, _| {
        doc["nodes"][2]["skin"] = json!(1)
    });
    let rebound = compare(path, "rebound.glb", "rig", 2);
    assert_eq!(
        rebound["rig"]["bindings"],
        json!([
            {"node":"Panel","a_node_index":2,"b_node_index":2,"a_skin_index":0,"b_skin_index":1}
        ])
    );
}

#[test]
fn malformed_secondary_skin_is_unverified() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fixture(&path.join("stock.glb"), |_, _| {});
    fixture(&path.join("broken.glb"), |doc, _| {
        doc["skins"][1]["inverseBindMatrices"] = json!(0)
    });
    let report = compare(path, "broken.glb", "rig", 1);
    assert_eq!(report["rig"]["status"], "unverified");
    assert!(report["rig"]["issues"][0]
        .as_str()
        .unwrap()
        .contains("B skin 1: inverse bind matrices need a FLOAT MAT4"));
}
