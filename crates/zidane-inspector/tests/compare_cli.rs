use serde_json::{json, Value};
use std::{fs, io::Cursor, path::Path, process::Command};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};

struct Asset {
    red: u8,
    width: u32,
    vertex: f32,
    joint_name: &'static str,
    interpolation: &'static str,
    corrupt_image: bool,
    unreadable_clip: bool,
}

impl Default for Asset {
    fn default() -> Self {
        Self {
            red: 25,
            width: 1,
            vertex: 1.0,
            joint_name: "root",
            interpolation: "LINEAR",
            corrupt_image: false,
            unreadable_clip: false,
        }
    }
}

impl Asset {
    fn save(&self, path: &Path) {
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
        add(&floats(&[0., 0., 0., self.vertex, 0., 0., 0., 1., 0.]));
        add(&floats(&[0., 1.]));
        add(&floats(&[0., 0., 0., 0., 1., 0.]));
        let mut image = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(self.width, 1, image::Rgba([self.red, 10, 20, 255]))
            .write_to(&mut image, image::ImageFormat::Png)
            .unwrap();
        add(if self.corrupt_image {
            b"unreadable PNG"
        } else {
            image.get_ref()
        });
        let target = if self.unreadable_clip {
            json!({"path":"pointer","extensions":{"KHR_animation_pointer":{"pointer":"/materials/0/alphaCutoff"}}})
        } else {
            json!({"node":0,"path":"translation"})
        };
        let doc = json!({
            "asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}], "bufferViews":views,
            "accessors":[
                {"type":"VEC3","componentType":5126,"bufferView":0,"count":3,"min":[0,0,0],"max":[self.vertex,1,0]},
                {"type":"SCALAR","componentType":5126,"bufferView":1,"count":2,"min":[0],"max":[1]},
                {"type":"VEC3","componentType":5126,"bufferView":2,"count":2}
            ],
            "nodes":[{"name":self.joint_name}], "skins":[{"joints":[0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "images":[{"bufferView":3,"mimeType":"image/png","name":"paint"}],
            "materials":[{"alphaMode":"MASK"}],
            "animations":[{"name":"move","channels":[{"sampler":0,"target":target}],"samplers":[
                {"input":1, "output":if self.unreadable_clip { 99 } else { 2 }, "interpolation":self.interpolation}
            ]}]
        });
        let mut data = serde_json::to_vec(&doc).unwrap();
        data.resize(data.len().next_multiple_of(4), b' ');
        let glb = Glb {
            version: 2,
            json: doc,
            chunks: vec![
                Chunk {
                    kind: CHUNK_JSON,
                    data,
                },
                Chunk {
                    kind: CHUNK_BIN,
                    data: bin,
                },
            ],
        };
        fs::write(path, glb.to_bytes()).unwrap();
    }
}

fn check(dir: &Path, files: [&str; 2], flags: &[&str], expected: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args(["compare", files[0], files[1], "--parts", "absent", "--json"])
        .args(flags)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(expected), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn fails_only_on_selected_changes_and_respects_texture_tolerance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Asset::default().save(&path.join("stock.glb"));
    Asset {
        red: 27,
        ..Asset::default()
    }
    .save(&path.join("paint.glb"));
    Asset {
        width: 2,
        ..Asset::default()
    }
    .save(&path.join("wider.glb"));
    Asset {
        vertex: 1.25,
        joint_name: "edited",
        interpolation: "STEP",
        ..Asset::default()
    }
    .save(&path.join("edited.glb"));
    Asset {
        interpolation: "STEP",
        ..Asset::default()
    }
    .save(&path.join("step.glb"));
    let clip = check(path, ["stock.glb", "step.glb"], &["--fail-on", "clips"], 2);
    assert_eq!(
        clip["clip_diffs"][0]["channels"][0]["changes"],
        json!(["interpolation"])
    );
    let paint = ["stock.glb", "paint.glb"];
    assert!(check(path, paint, &[], 0).get("check").is_none());
    assert_eq!(
        check(path, paint, &["--fail-on", "meshes,joints,clips"], 0)["check"]["status"],
        "passed"
    );
    assert_eq!(
        check(path, paint, &["--fail-on", "textures"], 2)["check"]["sections"][0]["changed"],
        true
    );
    assert_eq!(
        check(path, paint, &["--fail-on", "all", "--tol", "2"], 0)["check"]["exit_code"],
        0
    );
    let resized = check(
        path,
        ["stock.glb", "wider.glb"],
        &["--fail-on", "textures"],
        2,
    );
    assert_eq!(resized["changed_pixels"], 0);
    assert_eq!(resized["textures"][0]["status"], "changed");
    let edited = check(path, ["stock.glb", "edited.glb"], &["--fail-on", "all"], 2);
    assert_eq!(
        edited["check"]["sections"],
        json!([
            {"section":"textures","changed":false,"issues":[]}, {"section":"meshes","changed":true,"issues":[]},
            {"section":"weights","changed":false,"issues":[]}, {"section":"joints","changed":true,"issues":[]},
            {"section":"clips","changed":true,"issues":[]}, {"section":"materials","changed":false,"issues":[]},
            {"section":"rig","changed":true,"issues":[]}, {"section":"scene","changed":false,"issues":[]}
        ])
    );
}

#[test]
fn selected_unreadable_data_fails_closed_and_preserves_the_report() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Asset {
        corrupt_image: true,
        unreadable_clip: true,
        ..Asset::default()
    }
    .save(&path.join("broken.glb"));
    Asset {
        vertex: 1.25,
        corrupt_image: true,
        unreadable_clip: true,
        ..Asset::default()
    }
    .save(&path.join("broken-edited.glb"));
    let files = ["broken.glb", "broken.glb"];
    assert_eq!(
        check(path, files, &["--fail-on", "meshes"], 0)["check"]["status"],
        "passed"
    );
    let reported = check(path, files, &["--fail-on", "all"], 1);
    assert_eq!(reported["check"]["status"], "unverified");
    let issues = &reported["check"]["sections"];
    assert!(issues[0]["issues"][0].as_str().unwrap().contains("image 0"));
    assert!(issues[4]["issues"][0]
        .as_str()
        .unwrap()
        .contains("accessor 99"));
    let args = [
        "compare",
        "broken.glb",
        "broken-edited.glb",
        "--parts",
        "absent",
        "--fail-on",
        "all",
    ];
    let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("check      unverified") && text.contains("meshes  changed"),
        "{text}"
    );
}

#[test]
fn rejects_mistyped_or_incomplete_checks_before_running_compare() {
    for (args, msg) in [
        (&["--fail-on"][..], "requires a value"),
        (&["--fail-on", "clip"], "invalid --fail-on section"),
        (&["--fail-on=clips"][..], "unknown compare option"),
        (
            &["--fail-on", "clips", "--fail-on", "joints"],
            "use one --fail-on",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
            .args(["compare", "missing.glb", "also-missing.glb", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(msg),
            "{output:?}"
        );
    }
}
