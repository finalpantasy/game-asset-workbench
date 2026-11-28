use serde_json::json;
use wb_core::diff::{changed_triangles, diff};
use wb_core::glb::{Chunk, Glb, CHUNK_BIN, CHUNK_JSON};
use wb_core::Model;

fn model(parents: &[(Option<&str>, usize)]) -> Model {
    let positions = [0_f32, 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.];
    let mut bin: Vec<u8> = positions.into_iter().flat_map(f32::to_le_bytes).collect();
    bin.extend(
        [0_u16, 1, 2, 0, 2, 3]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    let primitive = json!({"attributes":{"POSITION":0},"indices":1});
    let meshes: Vec<_> = parents
        .iter()
        .map(|(name, count)| {
            let mut mesh = json!({"primitives":vec![primitive.clone();*count]});
            if let Some(name) = name {
                mesh["name"] = json!(name);
            }
            mesh
        })
        .collect();
    let doc = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":bin.len()}],
        "bufferViews":[{"buffer":0,"byteLength":48},{"buffer":0,"byteOffset":48,"byteLength":12}],
        "accessors":[{"bufferView":0,"type":"VEC3","componentType":5126,"count":4},
                     {"bufferView":1,"type":"SCALAR","componentType":5123,"count":6}],"meshes":meshes});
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
    Model::from_bytes(&glb.to_bytes()).unwrap()
}

#[test]
fn parent_name_occurrence_and_primitive_index_survive_display_name_collisions() {
    let a = model(&[
        (Some("Body"), 1),
        (Some("Body"), 2),
        (Some("Body#1"), 1),
        (None, 1),
    ]);
    let mut b = model(&[
        (Some("Body#1"), 1),
        (Some("Body"), 2),
        (Some("Body"), 1),
        (Some("mesh3"), 1),
    ]);
    b.meshes[3].uv[1][0] = 0.3;
    let d = diff(&a, &[], &b, &[], None, 0);
    let rows: Vec<_> = d
        .meshes
        .iter()
        .map(|m| {
            (
                m.a_source.map(|s| (s.mesh, s.primitive)),
                m.b_source.map(|s| (s.mesh, s.primitive)),
                m.status(),
                m.geometry_triangles_a,
                m.geometry_triangles_b,
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (Some((0, 0)), Some((1, 0)), "same", 0, 0),
            (Some((1, 0)), Some((2, 0)), "changed", 1, 1),
            (Some((1, 1)), None, "only in A", 2, 0),
            (Some((2, 0)), Some((0, 0)), "same", 0, 0),
            (Some((3, 0)), None, "only in A", 2, 0),
            (None, Some((1, 1)), "only in B", 0, 2),
            (None, Some((3, 0)), "only in B", 0, 2),
        ]
    );
    assert_eq!(
        changed_triangles(&a, &d),
        vec![
            [false, false],
            [true, false],
            [true, true],
            [false, false],
            [true, true]
        ]
    );
    assert_eq!(
        changed_triangles(&b, &d),
        vec![
            [false, false],
            [false, false],
            [true, true],
            [true, false],
            [true, true]
        ]
    );
}

#[test]
fn geometry_masks_distinguish_reordered_duplicate_and_reversed_faces() {
    let mut a = model(&[(Some("quad"), 1)]);
    let mut b = model(&[(Some("quad"), 1)]);
    a.meshes[0].tris.push([0, 1, 2]);
    b.meshes[0].tris = vec![[2, 3, 0], [1, 2, 0], [0, 3, 2]];
    let d = diff(&a, &[], &b, &[], None, 0);
    assert!(!d.meshes[0].triangles_same);
    for m in [&a, &b] {
        assert_eq!(changed_triangles(m, &d), vec![[false, false, true]]);
    }
    b.meshes[0].pos.push([0.; 3]);
    let d = diff(&a, &[], &b, &[], None, 0);
    assert_eq!(d.meshes[0].status(), "different shape");
    assert_eq!(changed_triangles(&a, &d), vec![[true, true, true]]);
    assert_eq!(changed_triangles(&b, &d), vec![[true, true, true]]);
}
