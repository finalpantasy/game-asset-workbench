use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

fn asset(path: &Path, vertex: f32, edit: impl FnOnce(&mut Value)) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bin: Vec<_> = [0_f32, 0., 0., vertex, 0., 0., 0., 1., 0.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let mut doc = json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}],
        "bufferViews":[{"buffer":0,"byteLength":bin.len()}],
        "accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3","count":3,"min":[0,0,0],"max":[vertex,1,0]}],
        "materials":[{"name":"Paint"}],
        "meshes":[{"name":"Panel","primitives":[{"attributes":{"POSITION":0},"material":0}]}],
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

fn run(work: &Path, flags: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(work)
        .args(["compare-tree", "stock", "candidate", "--json"])
        .args(flags)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["exit_code"], code);
    report
}

#[test]
fn reports_changed_pairs_and_both_one_sided_cases_in_relative_order() {
    let work = tempfile::tempdir().unwrap();
    let r = work.path();
    for side in ["stock", "candidate"] {
        asset(&r.join(side).join("same.GLB"), 1.0, |_| {});
        asset(
            &r.join(side).join("sub/panel.glb"),
            if side == "stock" { 1.0 } else { 1.5 },
            |_| {},
        );
        fs::write(r.join(side).join("ignored.txt"), b"noise").unwrap();
    }
    asset(&r.join("stock/old.glb"), 1.0, |_| {});
    asset(&r.join("candidate/new.glb"), 1.0, |_| {});
    let report = run(r, &[], 0);
    assert_eq!(
        report["summary"],
        json!({"same":1,"changed":1,"only_a":1,"only_b":1,"unverified":0})
    );
    let paths: Vec<_> = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap().replace('\\', "/"))
        .collect();
    assert_eq!(paths, ["new.glb", "old.glb", "same.GLB", "sub/panel.glb"]);
    assert_eq!(report["files"][3]["check"]["sections"][1]["changed"], true);
    run(r, &["--fail-on", "clips"], 2);
    assert_eq!(run(r, &["--flat"], 0)["summary"]["changed"], 0);
}

#[test]
fn section_selection_controls_exit_while_report_includes_all_checks() {
    let work = tempfile::tempdir().unwrap();
    let r = work.path();
    asset(&r.join("stock/panel.glb"), 1.0, |_| {});
    asset(&r.join("candidate/panel.glb"), 1.0, |doc| {
        doc["materials"][0]["doubleSided"] = json!(true)
    });
    let report = run(r, &["--fail-on", "meshes"], 0);
    assert_eq!(report["files"][0]["status"], "changed");
    assert_eq!(
        report["files"][0]["check"]["sections"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    run(r, &["--fail-on", "materials"], 2);
}

#[test]
fn bad_file_and_bad_attribute_keep_the_rest_of_the_report() {
    let work = tempfile::tempdir().unwrap();
    let r = work.path();
    asset(&r.join("stock/shape.glb"), 1.0, |_| {});
    asset(&r.join("candidate/shape.glb"), 1.0, |doc| {
        doc["accessors"][0]["type"] = json!("SCALAR")
    });
    asset(&r.join("stock/clean.glb"), 1.0, |_| {});
    asset(&r.join("candidate/clean.glb"), 2.0, |_| {});
    fs::write(r.join("candidate/unreadable.glb"), b"bad glb").unwrap();
    let report = run(r, &["--fail-on", "meshes"], 1);
    assert_eq!(
        report["summary"],
        json!({"same":0,"changed":1,"only_a":0,"only_b":0,"unverified":2})
    );
    assert!(report["files"][1]["error"]
        .as_str()
        .unwrap()
        .contains("POSITION needs VEC3"));
    assert!(report["files"][2]["error"]
        .as_str()
        .unwrap()
        .contains("missing glTF magic"));
}

fn scene_asset(path: &Path, edit: impl FnOnce(&mut Value)) {
    asset(path, 1.0, |doc| {
        let mut other = doc["meshes"][0].clone();
        other["name"] = json!("Spare");
        doc["meshes"].as_array_mut().unwrap().push(other);
        doc["nodes"] = json!([
            {"name":"Carrier","children":[1]}, {"name":"Prop","mesh":0,"translation":[0,1,0]},
            {"name":"Inactive","mesh":0}
        ]);
        doc["scenes"] = json!([{"nodes":[2]}, {"nodes":[0]}]);
        doc["scene"] = json!(1);
        edit(doc);
    });
}

fn compare_scene(root: &Path, candidate: &str, selection: &str, code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(root)
        .args([
            "compare",
            "baseline.glb",
            candidate,
            "--parts",
            "absent",
            "--json",
            "--fail-on",
            selection,
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn detects_scene_placement_changes_independently_of_mesh_geometry() {
    let work = tempfile::tempdir().unwrap();
    let r = work.path();
    scene_asset(&r.join("baseline.glb"), |_| {});
    scene_asset(&r.join("moved.glb"), |doc| {
        doc["nodes"][0]["translation"] = json!([2, 0, 0]);
        doc["nodes"][0]["scale"] = json!([2, 1, 1]);
        doc["nodes"][1]["mesh"] = json!(1);
    });
    let report = compare_scene(r, "moved.glb", "scene", 2);
    assert_eq!(
        report["scene"]["instances"],
        json!([{
            "name":"Prop","changes":["mesh_binding","translation","linear_transform"],
            "a_node":1,"b_node":1,"a_mesh":0,"b_mesh":1,
            "a_translation":[0.0,1.0,0.0],"b_translation":[2.0,1.0,0.0]
        }])
    );
    compare_scene(r, "moved.glb", "meshes", 0);

    scene_asset(&r.join("other-scene.glb"), |doc| doc["scene"] = json!(0));
    let report = compare_scene(r, "other-scene.glb", "scene", 2);
    let instances = report["scene"]["instances"].as_array().unwrap();
    assert_eq!(instances[0]["name"], "Inactive");
    assert_eq!(instances[0]["changes"], json!(["added"]));
    assert_eq!(instances[1]["name"], "Prop");
    assert_eq!(instances[1]["changes"], json!(["removed"]));
}

#[test]
fn scene_matches_reordered_tables_and_ignores_inactive_placement() {
    let work = tempfile::tempdir().unwrap();
    let r = work.path();
    scene_asset(&r.join("baseline.glb"), |_| {});
    scene_asset(&r.join("reindexed.glb"), |doc| {
        doc["nodes"].as_array_mut().unwrap().swap(0, 1);
        doc["nodes"][0]["mesh"] = json!(1);
        doc["nodes"][1]["children"] = json!([0]);
        doc["scenes"][1]["nodes"] = json!([1]);
        doc["nodes"][2]["mesh"] = json!(1);
        doc["nodes"][2]["translation"] = json!([100, 0, 0]);
        doc["meshes"].as_array_mut().unwrap().swap(0, 1);
    });
    assert_eq!(
        compare_scene(r, "reindexed.glb", "all", 0)["scene"]["status"],
        "same"
    );
}

#[test]
fn unverified_scene_reports_malformed_nodes_and_malformed_instancing() {
    let work = tempfile::tempdir().unwrap();
    let r = work.path();
    scene_asset(&r.join("baseline.glb"), |_| {});
    for (case, expected) in [
        ("child", "invalid child"),
        ("transform", "needs 3 finite numbers"),
        ("instancing", "EXT_mesh_gpu_instancing"),
    ] {
        let name = format!("{case}.glb");
        scene_asset(&r.join(&name), |doc| match case {
            "child" => doc["nodes"][0]["children"] = json!([99]),
            "transform" => doc["nodes"][1]["translation"] = json!([1, 2]),
            _ => {
                doc["nodes"][1]["extensions"] =
                    json!({"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":99}}})
            }
        });
        let report = compare_scene(r, &name, "scene", 1);
        assert_eq!(report["scene"]["status"], "unverified");
        assert!(report["scene"]["issues"][0]
            .as_str()
            .unwrap()
            .contains(expected));
    }
}

#[test]
fn missing_root_does_not_mark_the_other_trees_assets_as_removed() {
    let work = tempfile::tempdir().unwrap();
    let r = work.path();
    asset(&r.join("stock/sub/panel.glb"), 1.0, |_| {});
    let report = run(r, &["--fail-on", "all"], 1);
    assert_eq!(report["scan_errors"][0]["side"], "B");
    assert_eq!(report["scan_errors"][0]["path"], ".");
    assert_eq!(report["summary"]["only_a"], 0);
    assert_eq!(report["files"][0]["status"], "unverified");
}
