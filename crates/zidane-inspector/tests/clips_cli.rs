use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn fixture(dir: &Path, alter: impl FnOnce(&mut Value)) {
    let mut data = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut add = |kind: &str, width: usize, samples: &[f32]| {
        views.push(json!({"buffer":0,"byteOffset":data.len(),"byteLength":samples.len()*4}));
        accessors.push(json!({"bufferView":views.len()-1,"componentType":5126,"type":kind,"count":samples.len()/width}));
        data.extend(samples.iter().flat_map(|v| v.to_le_bytes()));
    };
    add("SCALAR", 1, &[1., 2.5]);
    add("VEC4", 4, &[0., 0., 0., 1., 0., 0., 0., -1.]);
    // Two cubic translation keys with identical values. Only the first key's outgoing tangent affects a segment.
    add(
        "VEC3",
        3,
        &[
            9., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 0., 8., 0., 0.,
        ],
    );
    add("SCALAR", 1, &[0., 0.5, 0., 1.]);
    let anim = json!({"name":"shared","samplers":[{"input":0,"output":1},{"input":0,"output":2,"interpolation":"CUBICSPLINE"},
        {"input":0,"output":3,"interpolation":"STEP"}],
        "channels":[{"sampler":0,"target":{"node":0,"path":"rotation"}},
                    {"sampler":1,"target":{"node":0,"path":"translation"}},
                    {"sampler":2,"target":{"node":1,"path":"weights"}}]});
    let mut doc = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":data.len()}],
        "bufferViews":views,"accessors":accessors,"nodes":[{"name":"Root"},{}],"animations":[anim,anim,anim]});
    doc["animations"][2].as_object_mut().unwrap().remove("name");
    alter(&mut doc);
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
                data,
            },
        ],
    };
    fs::write(dir.join("fixture.glb"), glb.to_bytes()).unwrap();
}

fn diff_fixture(alter: impl FnOnce(&mut Value)) -> Glb {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path(), alter);
    Glb::parse(&fs::read(dir.path().join("fixture.glb")).unwrap()).unwrap()
}

#[test]
fn exports_one_clip_and_reopens_with_the_same_channel_data() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path(), |doc| {
        doc["animations"][1]["name"] = json!("turn");
        doc["animations"][1]["extras"] = json!({"marker":"middle"});
        doc["animations"][1]["samplers"][0]["interpolation"] = json!("STEP");
    });
    let out = run(
        dir.path(),
        &[
            "clips",
            "fixture.glb",
            "--clip",
            "turn",
            "--out",
            "turn.glb",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        report["output"],
        json!({"path":"turn.glb","source_clip_index":1,"clip_index":0})
    );

    let input = fs::read(dir.path().join("fixture.glb")).unwrap();
    let source = Glb::parse(&input).unwrap();
    let exported = Glb::parse(&fs::read(dir.path().join("turn.glb")).unwrap()).unwrap();
    let mut expected = source.json.clone();
    expected["animations"] = json!([source.json["animations"][1]]);
    assert_eq!(exported.json, expected);
    assert_eq!(exported.bin(), source.bin());
    let result = run(dir.path(), &["clips", "turn.glb", "--json"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let reopened: Value = serde_json::from_slice(&result.stdout).unwrap();
    let mut clip = report["clips"][0].clone();
    clip["index"] = json!(0);
    assert_eq!(reopened["clips"], json!([clip]));

    let overwrite_input = run(
        dir.path(),
        &[
            "clips",
            "fixture.glb",
            "--clip-index",
            "1",
            "--out",
            "fixture.glb",
        ],
    );
    assert!(!overwrite_input.status.success());
    assert_eq!(fs::read(dir.path().join("fixture.glb")).unwrap(), input);
    let overwrite_result = run(
        dir.path(),
        &[
            "clips",
            "fixture.glb",
            "--clip-index",
            "0",
            "--out",
            "turn.glb",
        ],
    );
    assert!(!overwrite_result.status.success());
    assert_eq!(
        fs::read(dir.path().join("turn.glb")).unwrap(),
        exported.to_bytes()
    );
}

#[test]
fn requires_unambiguous_selection_and_keeps_external_paths_resolvable() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path(), |doc| {
        doc["images"] = json!([{"uri":"surface.png"}]);
    });
    fs::create_dir(dir.path().join("sub")).unwrap();
    for (args, expected) in [
        (vec!["--out", "result.glb"], "requires --clip"),
        (
            vec!["--clip", "shared", "--out", "result.glb"],
            "multiple clips",
        ),
        (
            vec!["--clip-index", "1", "--out", "sub/result.glb"],
            "beside the source",
        ),
    ] {
        let out = run(dir.path(), &[&["clips", "fixture.glb"][..], &args].concat());
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
    }
    assert!(!dir.path().join("result.glb").exists());
    assert!(!dir.path().join("sub/result.glb").exists());
    let result = run(
        dir.path(),
        &[
            "clips",
            "fixture.glb",
            "--clip-index",
            "2",
            "--out",
            "result.glb",
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output = Glb::parse(&fs::read(dir.path().join("result.glb")).unwrap()).unwrap();
    assert_eq!(output.list("animations").len(), 1);
    assert!(output.list("animations")[0].get("name").is_none());
    assert_eq!(output.json["images"][0]["uri"], "surface.png");
}

#[test]
fn compare_matches_duplicate_clips_and_reordered_channels() {
    let a = diff_fixture(|_| {});
    let b = diff_fixture(|doc| {
        let clips = doc["animations"].as_array_mut().unwrap();
        clips[0]["channels"].as_array_mut().unwrap().reverse();
        clips[1]["samplers"][0]["interpolation"] = json!("STEP");
        clips[2]["channels"][2]["target"] = json!({"path":"pointer","extensions":{
            "KHR_animation_pointer":{"pointer":"/materials/0/alphaCutoff"}}});
    });
    let rows = wb_core::clip_diff::compare(&a, &b);
    assert_eq!(rows[0].status, "same");
    assert_eq!((rows[1].a_index, rows[1].b_index), (Some(1), Some(1)));
    assert_eq!(rows[1].channels.len(), 1);
    assert_eq!(rows[1].channels[0].changes, ["interpolation"]);
    assert_eq!(rows[2].channels.len(), 2);
    assert_eq!(rows[2].channels[0].changes, ["removed"]);
    assert_eq!(rows[2].channels[1].target, "/materials/0/alphaCutoff");
    assert_eq!(rows[2].channels[1].changes, ["added"]);
}

#[test]
fn compare_reads_times_morph_weights_and_cubic_tangents() {
    let a = diff_fixture(|_| {});
    let mut b = diff_fixture(|_| {});
    for (view, component, value) in [(0, 1, 3f32), (2, 6, 0.25), (3, 3, 0.75)] {
        let base = b.json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize;
        let offset = base + 4 * component;
        b.chunks[1].data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let rows = wb_core::clip_diff::compare(&a, &b);
    for clip in rows {
        assert_eq!(clip.status, "changed");
        assert_eq!(clip.channels[0].changes, ["times"]);
        assert_eq!(clip.channels[1].changes, ["times", "values"]);
        assert_eq!(clip.channels[2].changes, ["times", "values"]);
        let cubic = clip.channels[1].first_value_change.as_ref().unwrap();
        assert_eq!(
            (cubic.key, cubic.part, cubic.component),
            (0, "out_tangent", 0)
        );
        let morph = clip.channels[2].first_value_change.as_ref().unwrap();
        assert_eq!((morph.key, morph.component, morph.after), (1, 1, 0.75));
    }
}

#[test]
fn compare_marks_unreadable_keys_and_distinguishes_unnamed_clips() {
    let a = diff_fixture(|_| {});
    let b = diff_fixture(|doc| {
        doc["accessors"][3]["sparse"] = json!({});
        doc["animations"][2]["name"] = json!("clip2");
    });
    let rows = wb_core::clip_diff::compare(&a, &b);
    assert_eq!(rows[0].status, "unverified");
    assert!(rows[0].channels[0].issues[0].contains("sparse"));
    assert_eq!((rows[2].status, rows[2].a_index), ("removed", Some(2)));
    assert_eq!((rows[3].status, rows[3].b_index), ("added", Some(2)));
}

#[test]
fn finds_duplicate_and_unnamed_clips_and_reads_key_values() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path(), |_| {});
    let run_json = |args: &[&str]| -> Value {
        let r = run(dir.path(), args);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        serde_json::from_slice(&r.stdout).unwrap()
    };
    let all = run_json(&["clips", "fixture.glb", "--json"]);
    assert_eq!(all["clips"].as_array().unwrap().len(), 3);
    assert_eq!(all["clips"][2]["name"], "clip2");
    let selected = run_json(&["clips", "--clip-index", "1", "fixture.glb", "--json"]);
    let clip = &selected["clips"][0];
    assert_eq!(clip["index"], 1);
    assert_eq!(clip["start_seconds"], 1.);
    assert_eq!(clip["duration_seconds"], 2.5);
    assert_eq!(clip["varying_channels"], 2);
    let ch = &clip["channels"];
    assert_eq!(ch[0]["node_name"], "Root");
    assert_eq!(ch[0]["key_values_vary"], false);
    assert_eq!(ch[1]["key_values_vary"], false);
    assert_eq!(ch[1]["nonzero_segment_tangents"], true);
    assert_eq!(ch[2]["key_count"], 2);
    assert_eq!(ch[2]["key_values_vary"], true);
    assert!(ch[2]["node_name"].is_null());
    for selector in [
        &["--clip", "shared"][..],
        &["--clip-index", "3"],
        &["--clip", "missing"],
        &["--clip", "clip2", "--clip-index", "0"],
    ] {
        let mut args = vec!["clips", "fixture.glb", "--json"];
        args.extend_from_slice(selector);
        let r = run(dir.path(), &args);
        assert_eq!(r.status.code(), Some(1));
        assert!(r.stdout.is_empty());
    }
}

#[test]
fn reports_invalid_sampler_links_and_incomplete_accessors() {
    let dir = tempfile::tempdir().unwrap();
    for (pointer, value, msg) in [
        (
            "/animations/0/channels/0/sampler",
            json!(5),
            "missing sampler",
        ),
        ("/accessors/0/count", json!(u64::MAX), "bufferView"),
        ("/accessors/0/type", json!("VEC3"), "FLOAT SCALAR"),
        (
            "/animations/0/channels/0/target/node",
            json!(12),
            "missing node",
        ),
        ("/accessors/3/count", json!(3), "invalid output accessor"),
    ] {
        fixture(dir.path(), |doc| *doc.pointer_mut(pointer).unwrap() = value);
        let r = run(dir.path(), &["clips", "fixture.glb", "--json"]);
        assert_eq!(r.status.code(), Some(1));
        let err = String::from_utf8_lossy(&r.stderr);
        assert!(err.contains(msg) && err.contains("clip 0"), "{err}");
        assert!(r.stdout.is_empty());
    }
}
