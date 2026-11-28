use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

fn fixture(dir: &Path, travel: f32, edit: impl FnOnce(&mut Value)) {
    let mut data = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut add = |kind: &str, width: usize, samples: &[f32]| {
        views.push(json!({"buffer":0,"byteOffset":data.len(),"byteLength":samples.len()*4}));
        accessors.push(json!({"bufferView":views.len()-1,"componentType":5126,"count":samples.len()/width,"type":kind}));
        data.extend(samples.iter().flat_map(|v| v.to_le_bytes()));
    };
    add("VEC3", 3, &[-0.5, 0., 0., 0.5, 0., 0., 0., 1., 0.]);
    add("SCALAR", 1, &[0., 1.]);
    add("VEC3", 3, &[0., 0., 0., travel, 0., 0.]);
    let mut doc = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":data.len()}],"bufferViews":views,"accessors":accessors,
        "nodes":[{"name":"joint"},{"mesh":0,"skin":0}],"skins":[{"joints":[0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "animations":[{"name":"move","samplers":[{"input":1,"output":2}],"channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}]}]});
    edit(&mut doc);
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
                data,
            },
        ],
    };
    fs::write(dir.join("move.glb"), model.to_bytes()).unwrap();
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn keeps_root_motion_in_a_fixed_grid_and_preserves_existing_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(dir, 4., |_| {});
    let args = [
        "sprite-sheet",
        "move.glb",
        "--clip-index",
        "0",
        "--frames",
        "3",
        "--columns",
        "2",
        "--size",
        "64",
        "--out",
        "sheet.png",
        "--json",
    ];
    let result = run(dir, &args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let meta: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(meta["width"], 128);
    assert_eq!(meta["height"], 128);
    assert_eq!(meta["frames"][2]["rect"], json!([0, 64, 64, 64]));
    assert!((meta["frames"][2]["time_seconds"].as_f64().unwrap() - 2. / 3.).abs() < 1e-6);
    let png = dir.join("sheet.png");
    let before = fs::read(&png).unwrap();
    let atlas = image::load_from_memory(&before).unwrap().to_rgba8();
    let mut lefts = Vec::new();
    for frame in meta["frames"].as_array().unwrap() {
        let xy = |key: &str, i: usize| frame[key][i].as_u64().unwrap() as u32;
        let (x, y) = (xy("rect", 0), xy("rect", 1));
        let (l, t, w, h) = (
            xy("visible_bounds", 0),
            xy("visible_bounds", 1),
            xy("visible_bounds", 2),
            xy("visible_bounds", 3),
        );
        assert!(l > 0 && t > 0 && l + w < 64 && t + h < 64 && w > 0 && h > 0);
        let mut bounds = [64, 64, 0, 0];
        for j in 0..64 {
            for i in 0..64 {
                if atlas.get_pixel(x + i, y + j)[3] != 0 {
                    bounds = [
                        bounds[0].min(i),
                        bounds[1].min(j),
                        bounds[2].max(i + 1),
                        bounds[3].max(j + 1),
                    ];
                }
            }
        }
        assert_eq!(bounds, [l, t, l + w, t + h]);
        lefts.push(l);
    }
    assert!(lefts.windows(2).all(|w| w[0] < w[1]) || lefts.windows(2).all(|w| w[0] > w[1]));
    assert!((64..128).all(|y| (64..128).all(|x| atlas.get_pixel(x, y)[3] == 0)));
    assert!(!run(dir, &args).status.success());
    assert_eq!(fs::read(png).unwrap(), before);
}

#[test]
fn renders_rigid_animation_and_static_instances_from_the_default_scene() {
    use image::GenericImageView;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(dir, 1.0, |doc| {
        doc.as_object_mut().unwrap().remove("skins");
        doc["nodes"] = json!([
            {"children":[1]}, {"mesh":0,"translation":[0.25,0,0]},
            {"mesh":0,"translation":[0,2,0]}, {"mesh":0,"translation":[100,0,0]}
        ]);
        doc["scenes"] = json!([{"nodes":[3]},{"nodes":[0,2]}]);
        doc["scene"] = json!(1);
    });
    let model = wb_core::Model::open(&dir.join("move.glb")).unwrap();
    let preview = wb_core::preview::Preview::new(&model, Some(0)).unwrap();
    let before = preview.pose(0.0).unwrap();
    let after = preview.pose(0.5).unwrap();
    assert_eq!(before.len(), 2);
    let src = &model.meshes[0].pos;
    assert_eq!(before[0].positions(src).next(), Some([-0.25, 0.0, 0.0]));
    assert_eq!(after[0].positions(src).next(), Some([0.25, 0.0, 0.0]));
    assert!(before[1].positions(src).eq(after[1].positions(src)));
    assert_eq!(after[1].positions(src).next(), Some([-0.5, 2.0, 0.0]));

    for (time, image) in [("0", "before.png"), ("0.5", "after.png")] {
        let out = run(
            dir,
            &[
                "render",
                "move.glb",
                "--clip",
                "move",
                "--time",
                time,
                "--model-only",
                "--transparent",
                "--size",
                "96",
                "--out",
                image,
            ],
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let before = image::open(dir.join("before.png")).unwrap().to_rgba8();
    let after = image::open(dir.join("after.png")).unwrap().to_rgba8();
    assert_ne!(before.as_raw(), after.as_raw());
    assert!(before.pixels().any(|p| p[3] > 0) && after.pixels().any(|p| p[3] > 0));

    let sprite = run(
        dir,
        &[
            "sprite-sheet",
            "move.glb",
            "--clip-index",
            "0",
            "--frames",
            "3",
            "--columns",
            "3",
            "--size",
            "96",
            "--out",
            "rigid.png",
            "--json",
        ],
    );
    assert!(
        sprite.status.success(),
        "{}",
        String::from_utf8_lossy(&sprite.stderr)
    );
    let sheet = image::open(dir.join("rigid.png")).unwrap().to_rgba8();
    assert_ne!(
        sheet.view(0, 0, 96, 96).to_image().into_raw(),
        sheet.view(192, 0, 96, 96).to_image().into_raw()
    );
    let meta: Value = serde_json::from_slice(&sprite.stdout).unwrap();
    assert_eq!(meta["duration_seconds"], 1.0);
    assert!(meta["frames"]
        .as_array()
        .unwrap()
        .iter()
        .all(|frame| frame["visible_bounds"].is_array()));
}

#[test]
fn refuses_invalid_jobs_before_creating_a_png() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(dir, 0., |_| {});
    for opts in [
        &["--clip", "missing"][..],
        &["--clip", "move", "--frames", "0"],
        &["--clip", "move", "--size", "100000"],
        &["--clip", "move", "--yaw", "NaN"],
        &["--clip-index", "0", "--clip", "move"],
    ] {
        let mut args = vec!["sprite-sheet", "move.glb", "--out", "unused.png"];
        args.extend_from_slice(opts);
        let r = run(dir, &args);
        assert_eq!(r.status.code(), Some(1), "{opts:?}");
        assert!(!dir.join("unused.png").exists());
    }
}
