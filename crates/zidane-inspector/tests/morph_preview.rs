use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use wb_core::{
    glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON},
    preview::Preview,
    Model,
};

#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Buffer {
    fn view(&mut self, data: &[u8]) -> usize {
        let index = self.views.len();
        self.views
            .push(json!({"buffer": 0, "byteOffset": self.bytes.len(), "byteLength": data.len()}));
        self.bytes.extend_from_slice(data);
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        index
    }

    fn floats(&mut self, kind: &str, width: usize, data: &[f32]) -> usize {
        let bytes: Vec<_> = data.iter().flat_map(|n| n.to_le_bytes()).collect();
        let view = self.view(&bytes);
        self.accessor(json!({"bufferView": view, "type": kind, "componentType": 5126, "count": data.len() / width}))
    }

    fn accessor(&mut self, spec: Value) -> usize {
        let index = self.accessors.len();
        self.accessors.push(spec);
        index
    }
}

fn fixture(sparse: bool, skinned: bool) -> Vec<u8> {
    let mut b = Buffer::default();
    let position = b.floats("VEC3", 3, &[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
    b.accessors[position]["min"] = json!([0, 0, 0]);
    b.accessors[position]["max"] = json!([1, 1, 0]);
    let x_delta = if sparse {
        let indices = b.view(&[1]);
        let values = b.view(&[2.0_f32, 0., 0.].map(f32::to_le_bytes).concat());
        b.accessor(json!({
            "type": "VEC3", "componentType": 5126, "count": 3,
            "sparse": {"count": 1, "indices": {"bufferView": indices, "componentType": 5121},
                       "values": {"bufferView": values}}
        }))
    } else {
        b.floats("VEC3", 3, &[0., 0., 0., 2., 0., 0., 0., 0., 0.])
    };
    b.accessors[x_delta]["min"] = json!([0, 0, 0]);
    b.accessors[x_delta]["max"] = json!([2, 0, 0]);
    let y_delta = b.floats("VEC3", 3, &[0., 0., 0., 0., 1., 0., 0., 0., 0.]);
    b.accessors[y_delta]["min"] = json!([0, 0, 0]);
    b.accessors[y_delta]["max"] = json!([0, 1, 0]);
    let times = b.floats("SCALAR", 1, &[0., 2.]);
    b.accessors[times]["min"] = json!([0]);
    b.accessors[times]["max"] = json!([2]);
    let shorter = b.floats("SCALAR", 1, &[0., 1.]);
    b.accessors[shorter]["min"] = json!([0]);
    b.accessors[shorter]["max"] = json!([1]);
    let weights = b.floats("SCALAR", 1, &[0., 0., 1., 1.]);
    let cubic = b.floats(
        "SCALAR",
        1,
        &[0., 0., 0., 0., 1., 0., 0., 0., 1., 1., 0., 0.],
    );
    let translation = b.floats("VEC3", 3, &[0., 0., 0., 3., 0., 0.]);
    let mut attributes = json!({"POSITION": position});
    if skinned {
        let joint_view = b.view(&[0; 12]);
        let joints = b.accessor(
            json!({"bufferView": joint_view, "type": "VEC4", "componentType": 5121, "count": 3}),
        );
        let weights = b.floats("VEC4", 4, &[1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]);
        attributes["JOINTS_0"] = json!(joints);
        attributes["WEIGHTS_0"] = json!(weights);
    }
    let weight_track = json!({"sampler": 0, "target": {"node": 0, "path": "weights"}});
    let mut doc = json!({
        "asset": {"version": "2.0"}, "buffers": [{"byteLength": b.bytes.len()}],
        "bufferViews": b.views, "accessors": b.accessors,
        "scene": 0, "scenes": [{"nodes": [0, 1, 2]}],
        "nodes": [{"mesh": 0}, {"mesh": 0, "weights": [0.5, 0.], "translation": [0., 2., 0.]},
                  {"name": "Joint", "scale": [2., 1., 1.]}],
        "meshes": [{"weights": [0.25, 0.5], "primitives": [
            {"attributes": attributes, "targets": [{"POSITION": x_delta}, {"POSITION": y_delta}]}
        ]}],
        "animations": [
            {"name": "linear", "channels": [weight_track, {"sampler": 1, "target": {"node": 0, "path": "translation"}}],
             "samplers": [{"input": times, "output": weights}, {"input": shorter, "output": translation}]},
            {"name": "step", "channels": [weight_track],
             "samplers": [{"input": times, "output": weights, "interpolation": "STEP"}]},
            {"name": "cubic", "channels": [weight_track],
             "samplers": [{"input": times, "output": cubic, "interpolation": "CUBICSPLINE"}]}
        ]
    });
    if skinned {
        doc["nodes"][0]["skin"] = json!(0);
        doc["skins"] = json!([{"joints": [2]}]);
    }
    let mut text = serde_json::to_vec(&doc).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    Glb {
        version: 2,
        json: doc,
        chunks: vec![
            Chunk {
                kind: CHUNK_JSON,
                data: text,
            },
            Chunk {
                kind: CHUNK_BIN,
                data: b.bytes,
            },
        ],
    }
    .to_bytes()
}

fn vertices(model: &Model, clip: Option<usize>, t: f32) -> Vec<[f32; 3]> {
    Preview::new(model, clip)
        .unwrap()
        .pose(t)
        .unwrap()
        .iter()
        .map(|p| p.positions(&model.meshes[p.mesh].pos).nth(1).unwrap())
        .collect()
}

#[test]
fn morphs_resolve_mesh_and_node_weights_and_sample_all_interpolations() {
    for sparse in [false, true] {
        let model = Model::from_bytes(&fixture(sparse, false)).unwrap();
        let fixed = [2., 2., 0.];
        assert_eq!(vertices(&model, None, 0.), [[1.5, 0.5, 0.], fixed]);
        assert_eq!(Preview::new(&model, Some(0)).unwrap().duration(), 2.);
        assert_eq!(vertices(&model, Some(0), 1.5), [[5.5, 0.75, 0.], fixed]);
        assert_eq!(vertices(&model, Some(0), 2.), [[1., 0., 0.], fixed]);
        assert_eq!(vertices(&model, Some(1), 1.5), [[1., 0., 0.], fixed]);
        assert_eq!(vertices(&model, Some(2), 1.), [[2.5, 0.5, 0.], fixed]);
    }
}

#[test]
fn morph_delta_is_applied_before_the_joint_scale() {
    let model = Model::from_bytes(&fixture(true, true)).unwrap();
    assert_eq!(vertices(&model, Some(2), 1.), [[5., 0.5, 0.], [2., 2., 0.]]);
}

fn gaw(dir: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    out.stdout
}

#[test]
fn render_and_sprite_sheet_show_the_same_morph_for_dense_and_sparse_positions() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (name, sparse) in [("dense", false), ("sparse", true)] {
        let model = format!("{name}.glb");
        fs::write(dir.join(&model), fixture(sparse, false)).unwrap();
        for (suffix, time) in [("first", "0"), ("middle", "1")] {
            gaw(
                dir,
                &[
                    "render",
                    &model,
                    "--clip",
                    "cubic",
                    "--time",
                    time,
                    "--size",
                    "64",
                    "--model-only",
                    "--transparent",
                    "--out",
                    &format!("{name}-{suffix}.png"),
                ],
            );
        }
        let meta: Value = serde_json::from_slice(&gaw(
            dir,
            &[
                "sprite-sheet",
                &model,
                "--clip",
                "cubic",
                "--frames",
                "2",
                "--columns",
                "2",
                "--size",
                "64",
                "--out",
                &format!("{name}-sheet.png"),
                "--json",
            ],
        ))
        .unwrap();
        assert_eq!(meta["frame_duration_seconds"], 1.0);
    }
    for suffix in ["first", "middle", "sheet"] {
        let dense = fs::read(dir.join(format!("dense-{suffix}.png"))).unwrap();
        let sparse = fs::read(dir.join(format!("sparse-{suffix}.png"))).unwrap();
        assert_eq!(dense, sparse);
    }
    let first = fs::read(dir.join("sparse-first.png")).unwrap();
    let middle = fs::read(dir.join("sparse-middle.png")).unwrap();
    assert_ne!(first, middle);
    let sheet = image::open(dir.join("sparse-sheet.png"))
        .unwrap()
        .to_rgba8();
    assert_ne!(
        image::imageops::crop_imm(&sheet, 0, 0, 64, 64).to_image(),
        image::imageops::crop_imm(&sheet, 64, 0, 64, 64).to_image()
    );
}
