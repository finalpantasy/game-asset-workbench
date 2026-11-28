use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

fn write_glb(path: &Path, json: Value, data: Vec<u8>) {
    let mut text = serde_json::to_vec(&json).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let glb = Glb {
        version: 2,
        json,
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
    fs::write(path, glb.to_bytes()).unwrap();
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn asset(path: &Path, sparse_index: Option<u8>) {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut add = |bytes: &[u8]| {
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len()}));
        bin.extend_from_slice(bytes);
        bin.resize(bin.len().next_multiple_of(4), 0);
    };
    let floats = |xs: &[f32]| {
        xs.iter()
            .copied()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    };
    add(&floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]));
    add(&floats(&[0., 1.]));
    let mut output = json!({"type":"VEC3","componentType":5126,"count":2});
    if let Some(index) = sparse_index {
        add(&[0, index]);
        add(&floats(&[0., 0., 0., 0.5, 0., 0.]));
        output["sparse"] = json!({"count":1,"indices":{"bufferView":2,"byteOffset":1,"componentType":5121},
                                         "values":{"bufferView":3,"byteOffset":12}});
    } else {
        add(&floats(&[0., 0., 0., 0.5, 0., 0.]));
        output["bufferView"] = json!(2);
    }
    let doc = json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}], "bufferViews":views,
        "accessors":[
            {"type":"VEC3","componentType":5126,"bufferView":0,"count":3,"min":[0,0,0],"max":[1,1,0]},
            {"type":"SCALAR","componentType":5126,"bufferView":1,"count":2,"min":[0],"max":[1]},
            output
        ],
        "nodes":[{"name":"Panel","mesh":0}],"scenes":[{"nodes":[0]}],"scene":0,
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "animations":[{"name":"slide","channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}],
                       "samplers":[{"input":1,"output":2}]}],
    });
    write_glb(path, doc, bin);
}

#[test]
fn sparse_and_dense_clips_match_and_render_identical_pngs() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    asset(&r.join("dense.glb"), None);
    asset(&r.join("sparse.glb"), Some(1));
    let out = run(
        r,
        &[
            "compare",
            "dense.glb",
            "sparse.glb",
            "--parts",
            "missing",
            "--fail-on",
            "all",
            "--json",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["clip_diffs"][0]["status"], "same");
    let clips = run(r, &["clips", "sparse.glb", "--json"]);
    assert!(clips.status.success(), "{clips:?}");
    let data: Value = serde_json::from_slice(&clips.stdout).unwrap();
    assert_eq!(data["clips"][0]["channels"][0]["key_values_vary"], true);
    for model in ["dense", "sparse"] {
        let out = run(
            r,
            &[
                "render",
                &format!("{model}.glb"),
                "--clip",
                "slide",
                "--time",
                "0.5",
                "--size",
                "64",
                "--model-only",
                "--transparent",
                "--out",
                &format!("{model}.png"),
            ],
        );
        assert!(out.status.success(), "{out:?}");
    }
    assert_eq!(
        fs::read(r.join("dense.png")).unwrap(),
        fs::read(r.join("sparse.png")).unwrap()
    );
}

#[test]
fn out_of_range_sparse_clip_index_is_unverified() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    asset(&r.join("dense.glb"), None);
    asset(&r.join("invalid.glb"), Some(2));
    let out = run(
        r,
        &[
            "compare",
            "dense.glb",
            "invalid.glb",
            "--parts",
            "missing",
            "--fail-on",
            "clips",
            "--json",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["clip_diffs"][0]["status"], "unverified");
    assert!(report["clip_diffs"][0]["channels"][0]["issues"][0]
        .as_str()
        .unwrap()
        .contains("sparse index 2 is outside"));
}

fn interleaved(index_width: usize, second: u32) -> Glb {
    let mut data = vec![0; 24];
    data[2..4].copy_from_slice(&32768u16.to_le_bytes());
    data[12..14].copy_from_slice(&65535u16.to_le_bytes());
    let offset = data.len();
    for value in [0u32, second] {
        data.extend_from_slice(&value.to_le_bytes()[..index_width]);
    }
    let value_offset = data.len();
    data.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f, 0, 0, 0, 0]);
    Glb {
        version: 2,
        json: json!({
            "buffers":[{"byteLength":data.len()}], "bufferViews":[
                {"buffer":0,"byteLength":24,"byteStride":8},
                {"buffer":0,"byteOffset":offset,"byteLength":index_width*2},
                {"buffer":0,"byteOffset":value_offset,"byteLength":8}
            ],
            "accessors":[{"bufferView":0,"byteOffset":2,"componentType":5123,"normalized":true,"type":"VEC2","count":3,
                "sparse":{"count":2,"indices":{"bufferView":1,"componentType":match index_width {1=>5121,2=>5123,_=>5125}},
                          "values":{"bufferView":2}}}]
        }),
        chunks: vec![Chunk {
            kind: CHUNK_BIN,
            data,
        }],
    }
}

#[test]
fn patches_interleaved_normalized_data_with_each_unsigned_index_type() {
    for width in [1, 2, 4] {
        let accessor = interleaved(width, 2).accessor(0).unwrap();
        assert_eq!((accessor.count, accessor.ncomp), (3, 2));
        assert_eq!(accessor.data, [1.0, 32767.0 / 65535.0, 0.0, 1.0, 0.0, 0.0]);
    }
}

#[test]
fn rejects_duplicate_indices_and_truncated_patches_before_decoding() {
    let duplicate = interleaved(2, 0);
    assert!(duplicate
        .accessor(0)
        .err()
        .unwrap()
        .contains("strictly increasing"));
    let mut truncated = interleaved(4, 2);
    truncated.json["bufferViews"][2]["byteLength"] = json!(7);
    assert!(truncated
        .accessor(0)
        .err()
        .unwrap()
        .contains("reads past its bufferView"));
    let mut oversized = interleaved(2, 2);
    let accessor = oversized.json["accessors"][0].as_object_mut().unwrap();
    accessor.remove("bufferView");
    accessor.remove("byteOffset");
    accessor.insert("count".into(), json!(100_000_000));
    assert!(oversized.accessor(0).err().unwrap().contains("256 MiB"));
}
