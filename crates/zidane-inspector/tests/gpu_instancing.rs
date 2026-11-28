use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use wb_core::{
    glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON},
    preview::Preview,
    Model,
};

fn fixture(path: &Path, second_x: f32, edit: impl FnOnce(&mut Value)) {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut add = |bytes: &[u8]| {
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len()}));
        bin.extend_from_slice(bytes);
        bin.resize(bin.len().next_multiple_of(4), 0);
    };
    let floats = |values: &[f32]| {
        values
            .iter()
            .copied()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    };
    add(&floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]));
    add(&floats(&[-2., 0., 0., second_x, 0., 0., 6., 0., 0.]));
    add(&[0, 0, 0, 127, 0, 0, 127, 0, 0, 0, 0, 129]);
    add(&floats(&[1., 1., 1., 0.5, 2., 1., 1., 1., 1.]));
    add(&[11, 12, 13]);
    let extension = "EXT_mesh_gpu_instancing";
    let mut doc = json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}], "bufferViews":views,
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":2,"componentType":5120,"type":"VEC4","count":3,"normalized":true},
            {"bufferView":3,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":4,"componentType":5121,"type":"SCALAR","count":3}
        ],
        "meshes":[{"name":"Panel","primitives":[{"attributes":{"POSITION":0}}]}],
        "nodes":[{"name":"Carrier","translation":[3,0,0],"scale":[2,1,1],"children":[1]},
                 {"name":"Panels","mesh":0,"extensions":{(extension):{"attributes":{
                    "TRANSLATION":1,"ROTATION":2,"SCALE":3,"_ID":4
                 }}}}],
        "extensionsUsed":[extension], "extensionsRequired":[extension],
        "scene":0, "scenes":[{"nodes":[0]}],
    });
    edit(&mut doc);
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

fn compare(dir: &Path, other: &str, code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args([
            "compare",
            "before.glb",
            other,
            "--parts",
            "absent",
            "--fail-on",
            "scene",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn previews_instance_trs_and_compares_only_the_edited_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(&dir.join("before.glb"), 2.0, |_| {});
    fixture(&dir.join("after.glb"), 3.5, |_| {});
    let model = Model::open(&dir.join("before.glb")).unwrap();
    let pose = Preview::new(&model, None).unwrap().pose(0.0).unwrap();
    assert_eq!(pose.len(), 3);
    let vertices = &model.meshes[0].pos;
    assert_eq!(pose[0].positions(vertices).next(), Some([-1., 0., 0.]));
    assert_eq!(pose[1].positions(vertices).nth(1), Some([6., 0., 0.]));
    assert_eq!(pose[1].positions(vertices).nth(2), Some([7., -2., 0.]));
    assert_eq!(pose[2].positions(vertices).next(), Some([15., 0., 0.]));
    let result = compare(dir, "after.glb", 2);
    assert_eq!(result["meshes"][0]["status"], "same");
    assert_eq!(
        result["scene"]["instances"],
        json!([{
            "name":"Panels", "a_node":1, "b_node":1, "a_mesh":0, "b_mesh":0, "changes":["translation"],
            "a_translation":[7.,0.,0.], "b_translation":[10.,0.,0.], "instance":1
        }])
    );
    assert_eq!(compare(dir, "before.glb", 0)["scene"]["status"], "same");
}

#[test]
fn mismatched_instance_attributes_are_unverified() {
    let tmp = tempfile::tempdir().unwrap();
    fixture(&tmp.path().join("before.glb"), 2.0, |_| {});
    fixture(&tmp.path().join("invalid.glb"), 2.0, |doc| {
        doc["accessors"][3]["count"] = json!(2)
    });
    let result = compare(tmp.path(), "invalid.glb", 1);
    assert!(result["scene"]["issues"][0]
        .as_str()
        .unwrap()
        .contains("differs from the other instance attributes"));
}
