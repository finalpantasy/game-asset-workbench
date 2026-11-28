use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn model(folder: &Path, doc: Value, bin: &[u8]) {
    use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};
    let mut encoded = serde_json::to_vec(&doc).unwrap();
    encoded.resize(encoded.len().next_multiple_of(4), b' ');
    let mut payload = bin.to_vec();
    payload.resize(payload.len().next_multiple_of(4), 0);
    let glb = Glb {
        version: 2,
        json: doc,
        chunks: vec![
            Chunk {
                kind: CHUNK_JSON,
                data: encoded,
            },
            Chunk {
                kind: CHUNK_BIN,
                data: payload,
            },
        ],
    };
    fs::write(folder.join("sample.glb"), glb.to_bytes()).unwrap();
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn usage_traces_shared_images_slots_uv_overrides_and_variant_primitives() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    model(
        dir,
        json!({"asset":{"version":"2.0"},
            "extensions":{"KHR_materials_variants":{"variants":[{"name":"Winter"}]}},
            "images":[{"name":"duplicate","uri":"stock.png"},{"name":"duplicate","uri":"stock.ktx2"},{"uri":"unused.png"}],
            "textures":[{"source":0,"extensions":{"KHR_texture_basisu":{"source":1}}},{"source":0}],
            "materials":[
                {"name":"coat","pbrMetallicRoughness":{"baseColorTexture":{"index":1,"texCoord":1,"extensions":{"KHR_texture_transform":{"texCoord":2}}}},
                 "normalTexture":{"index":0},"extras":{"irrelevantTexture":{"index":999}}},
                {"name":"coat","extensions":{"KHR_materials_clearcoat":{"clearcoatNormalTexture":{"index":1}}}},
                {"emissiveTexture":{"index":1}}],
            "meshes":[{"name":"body","primitives":[{"material":0,"extensions":{"KHR_materials_variants":{"mappings":[{"material":1,"variants":[0]}]}}},{"material":0}]},
                      {"name":"body","primitives":[{"material":1},{}]}]
        }),
        b"",
    );
    let list = |args: &[&str]| {
        let got = run(dir, args);
        assert!(
            got.status.success(),
            "{}",
            String::from_utf8_lossy(&got.stderr)
        );
        serde_json::from_slice::<Value>(&got.stdout).unwrap()
    };
    let plain = list(&["textures", "sample.glb", "--json"]);
    assert!(
        plain.get("materials").is_none() && plain["images"][0].get("texture_sources").is_none()
    );
    let report = list(&["textures", "--usage", "sample.glb", "--json"]);
    assert_eq!(
        report["images"][0]["texture_sources"],
        json!([{"texture_index":0,"via":"source"},{"texture_index":1,"via":"source"}])
    );
    assert_eq!(
        report["images"][1]["texture_sources"],
        json!([{"texture_index":0,"via":"KHR_texture_basisu"}])
    );
    assert_eq!(report["images"][2]["texture_sources"], json!([]));
    assert_eq!(
        report["textures"][0]["material_slots"],
        json!([{"material_index":0,"slot":"normalTexture","tex_coord":0}])
    );
    assert_eq!(
        report["textures"][1]["material_slots"],
        json!([
        {"material_index":0,"slot":"pbrMetallicRoughness.baseColorTexture","tex_coord":2},
        {"material_index":1,"slot":"extensions.KHR_materials_clearcoat.clearcoatNormalTexture","tex_coord":0},
        {"material_index":2,"slot":"emissiveTexture","tex_coord":0}])
    );
    assert_eq!(
        report["materials"][0]["primitives"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        report["materials"][0]["primitives"][1]["primitive_index"],
        1
    );
    assert_eq!(
        report["materials"][1]["primitives"],
        json!([
        {"mesh_index":0,"mesh_name":"body","primitive_index":0,"variants":[{"index":0,"name":"Winter"}]},
        {"mesh_index":1,"mesh_name":"body","primitive_index":0,"variants":[]}])
    );
    assert_eq!(report["materials"][2]["primitives"], json!([]));
    let out = run(dir, &["textures", "sample.glb", "--usage"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("TEXCOORD_2") && text.contains("variant [0] Winter"));
}

#[test]
fn usage_reports_the_location_of_a_dangling_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let base = json!({"asset":{"version":"2.0"},"images":[{"uri":"missing.png"}],"textures":[{"source":0}],
        "materials":[{"normalTexture":{"index":0}}], "meshes":[{"primitives":[{"material":0}]}]});
    for (pointer, location) in [
        ("/textures/0/source", "textures[0].source"),
        (
            "/materials/0/normalTexture/index",
            "materials[0].normalTexture.index",
        ),
        (
            "/meshes/0/primitives/0/material",
            "meshes[0].primitives[0].material",
        ),
    ] {
        let mut doc = base.clone();
        *doc.pointer_mut(pointer).unwrap() = json!(9);
        model(tmp.path(), doc, b"");
        let out = run(tmp.path(), &["textures", "sample.glb", "--usage", "--json"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains(location));
    }
}

#[test]
fn extracts_by_index_even_when_names_collide() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    model(
        dir,
        json!({"asset":{"version":"2.0"}, "buffers":[{"byteLength":11}],
        "bufferViews":[{"buffer":0,"byteLength":4},{"buffer":0,"byteOffset":4,"byteLength":7}],
        "images":[{"name":"sheet","bufferView":0,"mimeType":"image/png"},
                  {"name":"sheet.png","bufferView":1,"mimeType":"image/png"},
                  {"bufferView":0,"mimeType":"image/png"}]}),
        b"ABCDpayload",
    );
    let listed = run(dir, &["textures", "sample.glb", "--json"]);
    assert!(listed.status.success());
    let doc: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(doc["images"][2]["name"], "image2");
    assert_eq!(doc["images"][1]["bytes"], 7);
    let extract = [
        "textures",
        "sample.glb",
        "--extract",
        "1",
        "--out",
        "image.png",
        "--json",
    ];
    assert!(run(dir, &extract).status.success());
    assert_eq!(fs::read(dir.join("image.png")).unwrap(), b"payload");
    assert!(!run(dir, &extract).status.success());
    let swap = run(
        dir,
        &[
            "swap",
            "sample.glb",
            "--image",
            "sheet",
            "--png",
            "image.png",
            "--out",
            "new.glb",
        ],
    );
    assert!(!swap.status.success());
    assert!(String::from_utf8_lossy(&swap.stderr).contains("multiple images match"));
    assert!(!dir.join("new.glb").exists());
}

#[test]
fn uri_backed_images_are_listed_without_opening_their_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    model(
        dir,
        json!({"asset":{"version":"2.0"},
        "images":[{"uri":"missing.jpg"},{"uri":"data:image/png;base64,AAAA"},{"bufferView":0,"mimeType":"image/png"}],
        "buffers":[{"byteLength":5,"uri":"missing.bin"}],"bufferViews":[{"buffer":0,"byteLength":3}]}),
        b"",
    );
    let listed = run(dir, &["textures", "--json", "sample.glb"]);
    let doc: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(doc["images"][0]["uri"], "missing.jpg");
    assert_eq!(doc["images"][1]["storage"], "data-uri");
    assert_eq!(doc["images"][2]["storage"], "external-buffer");
    for index in ["0", "1", "2", "3", "-1"] {
        assert!(!run(
            dir,
            &[
                "textures",
                "sample.glb",
                "--extract",
                index,
                "--out",
                "image.png"
            ]
        )
        .status
        .success());
        assert!(!dir.join("image.png").exists());
    }
}

#[test]
fn rejects_views_extending_into_bin_padding_or_past_u64() {
    let tmp = tempfile::tempdir().unwrap();
    for offset in [1, u64::MAX] {
        model(
            tmp.path(),
            json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":3}],
            "bufferViews":[{"buffer":0,"byteOffset":offset,"byteLength":3}],
            "images":[{"bufferView":0,"mimeType":"image/jpeg"}]}),
            b"abc",
        );
        let res = run(
            tmp.path(),
            &[
                "textures",
                "sample.glb",
                "--extract",
                "0",
                "--out",
                "image.jpg",
            ],
        );
        assert_eq!(res.status.code(), Some(1));
        assert!(!tmp.path().join("image.jpg").exists());
    }
}

#[test]
fn compares_resolved_materials_through_reindexed_tables() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut add = |bytes: &[u8]| {
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":bytes.len()}));
        bin.extend_from_slice(bytes);
        bin.resize(bin.len().next_multiple_of(4), 0);
    };
    let positions = [0_f32, 0., 0., 1., 0., 0., 0., 1., 0.];
    add(&positions
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>());
    for red in [64, 192] {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([red, 10, 20, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        add(png.get_ref());
    }
    let variant = "KHR_materials_variants";
    let a = json!({"asset":{"version":"2.0"}, "buffers":[{"byteLength":bin.len()}], "bufferViews":views,
        "accessors":[{"bufferView":0,"count":3,"componentType":5126,"type":"VEC3"}],
        "images":[{"name":"paint","bufferView":1,"mimeType":"image/png"},{"name":"trim","bufferView":2,"mimeType":"image/png"}],
        "textures":[{"source":0,"sampler":0},{"source":1,"sampler":1}],
        "samplers":[{},{"wrapS":33071}],
        "materials":[{"name":"Paint","pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},
            {"name":"Trim","pbrMetallicRoughness":{"baseColorTexture":{"index":1}}}],
        "extensionsUsed":[variant],
        "extensions":{(variant):{"variants":[{"name":"Winter"},{"name":"Summer"}]}},
        "meshes":[{"name":"Panel","primitives":[{"attributes":{"POSITION":0},"material":0,
            "extensions":{(variant):{"mappings":[{"material":1,"variants":[0,1]}]}}}]}]
    });
    model(dir, a.clone(), &bin);
    fs::rename(dir.join("sample.glb"), dir.join("source.glb")).unwrap();
    let compare = |b: Value, sections: &str, code: i32| {
        model(dir, b, &bin);
        let out = run(
            dir,
            &[
                "compare",
                "source.glb",
                "sample.glb",
                "--parts",
                "absent",
                "--fail-on",
                sections,
                "--json",
            ],
        );
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };

    let mut reordered = a.clone();
    for table in ["materials", "textures", "images", "samplers"] {
        reordered[table].as_array_mut().unwrap().swap(0, 1);
    }
    for i in 0..2 {
        reordered["materials"][i]["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(i);
        reordered["textures"][i]["source"] = json!(i);
        reordered["textures"][i]["sampler"] = json!(i);
    }
    reordered["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"] =
        json!([1.0, 1.0, 1.0, 1.0]);
    reordered["samplers"][1]["wrapS"] = json!(10497);
    reordered["meshes"][0]["primitives"][0]["material"] = json!(1);
    reordered["meshes"][0]["primitives"][0]["extensions"][variant]["mappings"][0]["material"] =
        json!(0);
    reordered["extensions"][variant]["variants"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    let same = compare(reordered, "all", 0);
    assert_eq!(
        same["meshes"][0]["material"],
        json!({"status":"same","a_index":0,"b_index":1,"changes":[],"issues":[]})
    );

    let mut reassigned = a.clone();
    reassigned["meshes"][0]["primitives"][0]["material"] = json!(1);
    let report = compare(reassigned.clone(), "materials", 2);
    assert_eq!(report["changed_pixels"], 0);
    assert_eq!(
        report["meshes"][0]["material"]["changes"],
        json!(["name", "pbrMetallicRoughness.baseColorTexture"])
    );
    compare(reassigned, "meshes,textures", 0);

    let mut changed = a.clone();
    changed["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] =
        json!({"KHR_texture_transform":{"texCoord":1,"offset":[0.5,0.0]}});
    let report = compare(changed, "materials", 2);
    assert_eq!(
        report["meshes"][0]["material"]["changes"],
        json!([
            "variant \"Summer\": pbrMetallicRoughness.baseColorTexture",
            "variant \"Winter\": pbrMetallicRoughness.baseColorTexture"
        ])
    );

    let mut invalid = a;
    invalid["textures"][1]["source"] = json!(99);
    let report = compare(invalid, "materials", 1);
    assert_eq!(report["meshes"][0]["material"]["status"], "unverified");
    assert!(report["check"]["sections"][0]["issues"][0]
        .as_str()
        .unwrap()
        .contains("image index 99"));
}

#[test]
fn swap_and_compare_track_each_occurrence_across_reordered_images() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut images = Vec::new();
    let mut views = Vec::new();
    let mut bin = Vec::new();
    for (i, name) in ["sheet", "other", "sheet", "sheet.png"].iter().enumerate() {
        let start = bin.len();
        let tex = image::RgbaImage::from_pixel(1, 1, image::Rgba([i as u8, 10, 20, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        tex.write_to(&mut png, image::ImageFormat::Png).unwrap();
        bin.extend_from_slice(png.get_ref());
        views.push(json!({"buffer":0,"byteOffset":start,"byteLength":png.get_ref().len()}));
        images.push(json!({"name":name,"mimeType":"image/png","bufferView":i}));
        bin.resize(bin.len().next_multiple_of(4), 0);
    }
    let positions = [0_f32, 0., 0., 1., 0., 0., 0., 1., 0.];
    views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":36}));
    bin.extend(positions.into_iter().flat_map(f32::to_le_bytes));
    let primitives: Vec<_> = (0..images.len())
        .map(|i| json!({"attributes":{"POSITION":0},"material":i}))
        .collect();
    let textures: Vec<_> = (0..images.len()).map(|i| json!({"source":i})).collect();
    let materials: Vec<_> = (0..images.len())
        .map(|i| json!({"pbrMetallicRoughness":{"baseColorTexture":{"index":i}}}))
        .collect();
    let mut doc = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":bin.len()}],
        "bufferViews":views,"images":images,"textures":textures,"materials":materials,
        "accessors":[{"bufferView":4,"count":3,"componentType":5126,"type":"VEC3"}],"meshes":[{"primitives":primitives}]});
    model(dir, doc.clone(), &bin);
    let json_run = |args: &[&str]| -> Value {
        let out = run(dir, args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    json_run(&[
        "textures",
        "sample.glb",
        "--extract",
        "0",
        "--out",
        "paint.png",
        "--json",
    ]);
    let swapped = json_run(&[
        "swap",
        "--image-index",
        "2",
        "sample.glb",
        "--png",
        "paint.png",
        "--out",
        "swapped.glb",
        "--parts",
        "absent",
        "--json",
    ]);
    assert_eq!(swapped["image_index"], 2);
    assert_eq!(swapped["changed_pixels"], 1);
    let diff = json_run(&[
        "compare",
        "sample.glb",
        "swapped.glb",
        "--parts",
        "absent",
        "--json",
    ]);
    assert_eq!(diff["changed_pixels"], 1);
    assert_eq!(diff["textures"][2]["bbox"], json!([0, 0, 1, 1]));
    let a = wb_core::Model::open(&dir.join("sample.glb")).unwrap();
    let b = wb_core::Model::open(&dir.join("swapped.glb")).unwrap();
    let differences = wb_core::diff::diff(
        &a,
        &wb_core::image_textures(&a),
        &b,
        &wb_core::image_textures(&b),
        None,
        0,
    );
    for side in [&a, &b] {
        assert_eq!(
            wb_core::diff::changed_triangles(side, &differences),
            vec![vec![false], vec![false], vec![true], vec![false]]
        );
    }
    // Move the unique name, add a third exact duplicate, and remove the suffix variant.
    doc["images"] = json!([images[1], images[0], images[2], images[0]]);
    model(dir, doc, &bin);
    let reordered = json_run(&[
        "compare",
        "swapped.glb",
        "sample.glb",
        "--parts",
        "absent",
        "--json",
    ]);
    let pairs: Vec<_> = reordered["textures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!([r["a_index"], r["b_index"], r["status"]]))
        .collect();
    assert_eq!(
        json!(pairs),
        json!([
            [0, 1, "same"],
            [1, 0, "same"],
            [2, 2, "changed"],
            [3, null, "only in A"],
            [null, 3, "only in B"]
        ])
    );
}
