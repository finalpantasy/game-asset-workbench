use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::json;
use std::io::Cursor;
use wb_core::defects::{self, ShotCtx};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};
use wb_core::golden::Shot;
use wb_core::perceptual::Rgb;
use wb_core::render::Camera;
use wb_core::{diff, image_textures, relayout, swap, Model};

fn png(width: u32, height: u32, shade: u8) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    RgbaImage::from_pixel(width, height, Rgba([shade, shade, shade, 255]))
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn two_triangles(separate_uvs: bool, shade: u8) -> Model {
    let positions: [[f32; 3]; 6] = [
        [-2.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [-2.0, 1.0, 0.0],
        [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 1.0, 0.0],
    ];
    let island = [[0.125f32, 0.125], [0.375, 0.125], [0.125, 0.375]];
    let shift = if separate_uvs { 0.5 } else { 0.0 };
    let uvs = island.into_iter().chain(island.map(|[u, v]| [u + shift, v]));
    let position_bytes: Vec<_> = positions.into_iter().flatten().flat_map(f32::to_le_bytes).collect();
    let uv_bytes: Vec<_> = uvs.flatten().flat_map(f32::to_le_bytes).collect();
    let index_bytes: Vec<_> = (0..6u16).flat_map(u16::to_le_bytes).collect();
    let image_bytes = png(16, 16, shade);
    let mut bin = Vec::new();
    let views: Vec<_> = [position_bytes, uv_bytes, index_bytes, image_bytes].into_iter().map(|bytes| {
        bin.resize(bin.len().next_multiple_of(4), 0);
        let view = json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()});
        bin.extend(bytes);
        view
    }).collect();
    let doc = json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}], "meshes": [{"name": "panels", "primitives": [{
            "attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0
        }]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 6, "type": "VEC3", "min": [-2.0, 0.0, 0.0], "max": [2.0, 1.0, 0.0]},
            {"bufferView": 1, "componentType": 5126, "count": 6, "type": "VEC2"},
            {"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"}
        ],
        "materials": [{"doubleSided": true, "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
        "textures": [{"source": 0}], "images": [{"name": "panels.png", "bufferView": 3, "mimeType": "image/png"}],
        "buffers": [{"byteLength": bin.len()}], "bufferViews": views
    });
    let mut json_bytes = serde_json::to_vec(&doc).unwrap();
    json_bytes.resize(json_bytes.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let glb = Glb { version: 2, json: doc, chunks: vec![
        Chunk { kind: CHUNK_JSON, data: json_bytes }, Chunk { kind: CHUNK_BIN, data: bin },
    ] };
    Model::from_bytes(&glb.to_bytes()).unwrap()
}

#[test]
fn compare_localizes_uv_changes_without_reporting_paint_or_geometry() {
    let stock = two_triangles(false, 128);
    let separated = two_triangles(true, 128);
    let changes = diff::diff(&stock, &image_textures(&stock), &separated, &image_textures(&separated), None, 0);
    let mesh = &changes.meshes[0];
    assert_eq!(changes.changed_pixels(), 0);
    assert_eq!((mesh.moved_vertices, mesh.uv_changed_vertices, mesh.triangles_same), (0, 3, true));
    assert_eq!(diff::changed_triangles(&separated, &changes), vec![vec![false, true]]);
}

#[test]
fn relayout_requires_both_unique_texels_and_preserved_appearance() {
    let stock = two_triangles(false, 128);
    let same = relayout::check(&stock, &stock, &[0.0], 96);
    assert!(same.views[0].model_px > 100 && same.looks_same());
    assert!(!same.unique() && !same.passed());

    let separated = two_triangles(true, 128);
    let clean = relayout::check(&stock, &separated, &[0.0], 96);
    assert_eq!(clean.meshes[0].shared_texels[1], 0);
    assert!(clean.passed());

    let recolored = two_triangles(true, 240);
    let altered = relayout::check(&stock, &recolored, &[0.0], 96);
    assert!(altered.unique() && !altered.looks_same() && !altered.passed());
}

#[test]
fn relayout_rejects_missing_and_extra_meshes_even_when_the_render_matches() {
    let single = two_triangles(true, 128);
    let mut double = two_triangles(true, 128);
    double.meshes.push(two_triangles(true, 128).meshes.remove(0));
    for (original, candidate) in [(&double, &single), (&single, &double)] {
        let checks = relayout::check(original, candidate, &[0.0], 96);
        assert!(checks.looks_same() && checks.unique());
        assert!(!checks.passed(), "a layout must preserve all meshes");
    }
}

#[test]
fn relayout_rejects_subpixel_geometry_changes_with_the_same_triangle_counts() {
    let stock = two_triangles(true, 128);
    let mut shifted = two_triangles(true, 128);
    shifted.meshes[0].pos[0][0] += 0.0001;
    let checks = relayout::check(&stock, &shifted, &[0.0], 96);
    assert!(checks.looks_same() && checks.unique() && checks.same_triangles());
    assert!(!checks.passed(), "a layout must keep the original triangle positions");
}

#[test]
fn relayout_accepts_triangle_reordering_and_vertices_split_at_uv_seams() {
    let stock = two_triangles(false, 128);
    let mut laid_out = two_triangles(true, 128);
    let mesh = &mut laid_out.meshes[0];
    mesh.pos.push(mesh.pos[0]);
    mesh.uv.push(mesh.uv[0]);
    mesh.joints.push(mesh.joints[0]);
    mesh.weights.push(mesh.weights[0]);
    mesh.tris[0] = [1, 2, 6];
    mesh.tris.swap(0, 1);
    assert!(relayout::check(&stock, &laid_out, &[0.0], 96).passed());
}

fn speck_fixture(plant_dots: bool) -> defects::SpeckOut {
    let model = two_triangles(true, 128);
    let texture = image_textures(&model);
    let pose = model.posed(None, 0.0);
    let size = 32;
    let mut rgba = Vec::new();
    let mut pick = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let front = y < 12 || (y == 12 && x % 4 == 0);
            let speck = plant_dots && y == 22 && [5, 9, 13].contains(&x);
            let shade = if front || speck { 220 } else { 40 };
            rgba.extend_from_slice(&[shade, shade, shade, 255]);
            pick.push(if front { 0 } else { 1 });
        }
    }
    let shot = Shot { rgb: Rgb::from_rgba8(size, size, &rgba, [0; 3]), pick };
    let context = ShotCtx { name: "card-edge".into(), px: size, cam: Camera::frame(&model), pose: &pose, shot: &shot };
    defects::specks(&model, &texture, &context, &[true, true])
}

#[test]
fn speck_detection_distinguishes_card_edges_from_paint_dots() {
    let clean = speck_fixture(false);
    assert_eq!(clean.dots, 0, "a stair-stepped occlusion edge is not paint specks");
    let painted = speck_fixture(true);
    assert_eq!(painted.dots, 3, "opaque dots on the card still count");
    assert_eq!(painted.defects.len(), 1);
}

#[test]
fn texture_swap_keeps_the_mesh_and_refuses_a_different_aspect_ratio() {
    let stock = two_triangles(false, 128);
    let original = stock.glb.to_bytes();
    assert_eq!(swap::swap(&stock, "panels", &stock.images[0].bytes).unwrap().bytes, original);
    let result = swap::swap(&stock, "panels", &png(16, 16, 240)).unwrap();
    let edited = Model::from_bytes(&result.bytes).unwrap();
    let changes = diff::diff(&stock, &image_textures(&stock), &edited, &image_textures(&edited), None, 0);
    assert_eq!(changes.changed_pixels(), 256);
    assert!(changes.meshes.iter().all(|mesh| mesh.status() == "same"));
    assert!(swap::swap(&stock, "panels", &png(16, 8, 240)).err().unwrap().contains("stretch"));
}
