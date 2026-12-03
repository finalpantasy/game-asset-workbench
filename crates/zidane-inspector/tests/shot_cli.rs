use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

fn fixture(path: &Path) -> Vec<u8> {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    {
        let mut append = |data: &[u8]| {
            let offset = bin.len().next_multiple_of(4);
            bin.resize(offset, 0);
            bin.extend_from_slice(data);
            views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":data.len()}));
            views.len() - 1
        };
        for center in [-1.0f32, 1.0] {
            let pos = [
                center - 0.9,
                -0.8,
                0.0,
                center + 0.9,
                -0.8,
                0.0,
                center,
                0.8,
                0.0,
            ];
            let uv = [0.1f32, 0.4, 0.9, 0.4, 0.5, 0.8];
            for (values, kind) in [(pos.as_slice(), "VEC3"), (uv.as_slice(), "VEC2")] {
                let bytes: Vec<_> = values.iter().flat_map(|n| n.to_le_bytes()).collect();
                accessors.push(
                    json!({"bufferView":append(&bytes),"componentType":5126,"count":3,"type":kind}),
                );
            }
        }
        for color in [[240, 20, 30, 255], [25, 210, 50, 255]] {
            let mut png = Vec::new();
            PngEncoder::new(&mut png)
                .write_image(&color, 1, 1, ExtendedColorType::Rgba8)
                .unwrap();
            append(&png);
        }
    }
    let doc = json!({"asset":{"version":"2.0"},
        "buffers":[{"byteLength":bin.len()}],"bufferViews":views,"accessors":accessors,
        "images":[{"bufferView":4,"mimeType":"image/png"},{"bufferView":5,"mimeType":"image/png"}],
        "textures":[{"source":0},{"source":1}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},
                     {"pbrMetallicRoughness":{"baseColorTexture":{"index":1}}}],
        "meshes":[
            {"name":"left","primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":1}]},
            {"name":"right","primitives":[{"attributes":{"POSITION":2,"TEXCOORD_0":3},"material":0}]}
        ],
        "nodes":[{"mesh":0},{"mesh":1}],"scenes":[{"nodes":[0,1]}],"scene":0});
    let mut json = serde_json::to_vec(&doc).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let data = Glb {
        version: 2,
        json: doc,
        chunks: vec![
            Chunk {
                kind: CHUNK_JSON,
                data: json,
            },
            Chunk {
                kind: CHUNK_BIN,
                data: bin,
            },
        ],
    }
    .to_bytes();
    fs::write(path, &data).unwrap();
    data
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .env_remove("GAW_PROJECT")
        .args(["--project", "."])
        .args(args)
        .output()
        .unwrap()
}

fn values(path: &Path, dtype: &str, shape: &str) -> Vec<[u8; 4]> {
    let data = fs::read(path).unwrap();
    assert_eq!(&data[..8], b"\x93NUMPY\x01\x00");
    let offset = 10 + u16::from_le_bytes(data[8..10].try_into().unwrap()) as usize;
    let header = std::str::from_utf8(&data[10..offset]).unwrap();
    assert!(header.contains(dtype) && header.contains(shape));
    data[offset..]
        .chunks_exact(4)
        .map(|b| b.try_into().unwrap())
        .collect()
}

#[test]
fn shot_maps_share_one_grid_and_keep_the_correct_atlas() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let original = fixture(&root.join("model.glb"));
    let args = [
        "shot",
        "model.glb",
        "--out-dir",
        "capture",
        "--size",
        "64",
        "--yaw",
        "0",
        "--ortho-scale",
        "4",
        "--distance",
        "5",
        "--target",
        "0,0,0",
        "--passes",
        "albedo,id,uv,position,depth",
    ];
    let result = run(root, &args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let shot = root.join("capture");
    let albedo = image::open(shot.join("albedo.png")).unwrap().to_rgba8();
    assert_eq!(albedo.get_pixel(16, 36).0, [25, 210, 50, 255]);
    assert_eq!(albedo.get_pixel(48, 36).0, [240, 20, 30, 255]);
    assert_eq!(albedo.get_pixel(0, 0).0, [0; 4]);
    let pixel = 36 * 64 + 16;
    let ids = values(&shot.join("id.npy"), "<u4", "(64, 64)");
    assert_eq!(u32::from_le_bytes(ids[pixel]), 1);
    assert_eq!(u32::from_le_bytes(ids[pixel + 32]), 2);
    assert_eq!(u32::from_le_bytes(ids[0]), 0);
    let mapping: Value = serde_json::from_slice(&fs::read(shot.join("id.json")).unwrap()).unwrap();
    assert_eq!(mapping["instances"][0]["image"], 1);
    let triangles = values(&shot.join("triangle.npy"), "<i4", "(64, 64)");
    assert_eq!(i32::from_le_bytes(triangles[pixel + 32]), 1);
    assert_eq!(i32::from_le_bytes(triangles[0]), -1);
    let depth = values(&shot.join("depth.npy"), "<f4", "(64, 64)");
    assert!((f32::from_le_bytes(depth[pixel]) - 5.0).abs() < 1e-5);
    assert_eq!(f32::from_le_bytes(depth[0]), f32::INFINITY);
    let uv = values(&shot.join("uv.npy"), "<f4", "(64, 64, 2)");
    assert!((f32::from_le_bytes(uv[pixel * 2]) - 0.5138889).abs() < 1e-5);
    assert!(f32::from_le_bytes(uv[0]).is_nan());
    let position = values(&shot.join("position.npy"), "<f4", "(64, 64, 3)");
    let actual = &position[pixel * 3..pixel * 3 + 3];
    for (&component, expected) in actual.iter().zip([-0.96875, -0.28125, 0.0]) {
        assert!((f32::from_le_bytes(component) - expected).abs() < 1e-5);
    }
    let receipt = fs::read(shot.join("camera.json")).unwrap();
    assert!(!run(root, &args).status.success());
    assert_eq!(fs::read(shot.join("camera.json")).unwrap(), receipt);
    assert_eq!(fs::read(root.join("model.glb")).unwrap(), original);
}

#[test]
fn saved_view_colors_follow_embedded_images_instead_of_mesh_order() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(&root.join("model.glb"));
    fs::create_dir(root.join("views")).unwrap();
    fs::write(
        root.join("views/saved-views.json"),
        json!({"views":[{
            "name":"atlas","yaw_deg":0,"pitch_deg":0,"dist":5,"target":[0,0,0],
            "fov_y_deg":30,"ortho":true,"ortho_half":2
        }]})
        .to_string(),
    )
    .unwrap();
    let result = run(
        root,
        &[
            "views",
            "render",
            "model.glb",
            "--size",
            "64,64",
            "--out-dir",
            "rendered",
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let image = image::open(root.join("rendered/atlas.png"))
        .unwrap()
        .to_rgba8();
    assert_eq!(image.get_pixel(16, 36).0, [25, 210, 50, 255]);
    assert_eq!(image.get_pixel(48, 36).0, [240, 20, 30, 255]);
}
