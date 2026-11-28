//! Private FFIX compare and skinning regressions.
mod support;
use support::fixture;
use wb_core::{diff, image_textures, Model};

fn open(key: &str) -> Model {
    Model::open(&fixture(key)).unwrap()
}

#[test]
#[ignore = "requires private FFIX fixtures (GAW_FFIX_FIXTURES)"]
fn rest_pose_skinning_keeps_positions() {
    let m = open("zidane_stock");
    let posed = m.posed(None, 0.0);
    let mut worst = 0f32;
    for (mesh, p) in m.meshes.iter().zip(&posed) {
        assert_eq!(mesh.pos.len(), p.len());
        for (a, b) in mesh.pos.iter().zip(p) {
            for k in 0..3 {
                worst = worst.max((a[k] - b[k]).abs());
            }
        }
    }
    // The bind pose is the rest pose, so skinning with no clip must not move anything.
    assert!(worst < 1e-3, "rest pose moved a vertex by {worst}");
}

#[test]
#[ignore = "requires private FFIX fixtures (GAW_FFIX_FIXTURES)"]
fn clips_move_the_model() {
    let m = open("zidane_stock");
    let walk = m.clips.iter().position(|c| c == "walk").expect("walk clip");
    let d = m.clip_duration(walk);
    assert!(d > 0.0);
    let rest = m.posed(None, 0.0);
    let mid = m.posed(Some(walk), d * 0.5);
    let moved = rest.iter().zip(&mid).flat_map(|(a, b)| a.iter().zip(b)).filter(|(a, b)| (0..3).any(|k| (a[k] - b[k]).abs() > 1e-3)).count();
    assert!(moved > 1000, "walk at mid-clip moved only {moved} vertices");
}

#[test]
#[ignore = "requires private FFIX fixtures (GAW_FFIX_FIXTURES)"]
fn stock_against_itself_is_unchanged() {
    let m = open("zidane_stock");
    let n = open("zidane_stock");
    let (mt, nt) = (image_textures(&m), image_textures(&n));
    let d = diff::diff(&m, &mt, &n, &nt, None, 0);
    assert!(d.identical_files);
    assert_eq!(d.changed_pixels(), 0);
    assert!(d.meshes.iter().all(|x| x.status() == "same"));
    assert!(diff::changed_triangles(&m, &d).iter().flatten().all(|c| !c));
}

#[test]
#[ignore = "requires private FFIX fixtures (GAW_FFIX_FIXTURES)"]
fn glove_uv_repair_changes_only_uvs() {
    let (paint, repair) = (open("zidane_texture_only"), open("zidane_glove_repair"));
    let (pt, rt) = (image_textures(&paint), image_textures(&repair));
    let d = diff::diff(&paint, &pt, &repair, &rt, None, 0);
    assert_eq!(d.changed_pixels(), 0, "the two glove files share their textures");
    let body = d.meshes.iter().find(|m| m.name == "mesh0").unwrap();
    assert_eq!((body.moved_vertices, body.uv_changed_vertices, body.triangles_same), (0, 242, true));
    assert_eq!(d.meshes.iter().find(|m| m.name == "mesh1").unwrap().status(), "same");
    // The repaired UVs light up as changed triangles on the body only.
    let ct = diff::changed_triangles(&repair, &d);
    let n: Vec<usize> = ct.iter().map(|m| m.iter().filter(|&&c| c).count()).collect();
    assert!(n[0] > 0 && n[1] == 0, "changed triangles per mesh: {n:?}");
}

/// Kit part names left untouched on the body texture (98_1) between two files.
fn untouched_on_body(a: &Model, b: &Model) -> Vec<String> {
    let parts = wb_core::analysis::Parts::load(&fixture("zidane_parts")).unwrap();
    let d = diff::diff(a, &image_textures(a), b, &image_textures(b), Some(&parts), 0);
    let side = |m: &Model| (diff::changed_triangles(m, &d), (0..m.meshes.len()).map(|i| parts.triangle_parts(m, i)).collect::<Vec<_>>());
    let ((ca, pa), (cb, pb)) = (side(a), side(b));
    let u = diff::untouched_parts(&d, &parts, [diff::Side { model: a, changed: &ca, tri_parts: &pa }, diff::Side { model: b, changed: &cb, tri_parts: &pb }]);
    let ti = d.textures.iter().position(|t| t.name == "98_1").unwrap();
    u[ti].iter().map(|&id| parts.name(id).to_owned()).collect()
}

#[test]
#[ignore = "requires private FFIX fixtures (GAW_FFIX_FIXTURES)"]
fn untouched_parts_follow_pixels_and_uvs() {
    let (g5, v29b) = (open("zidane_glove_repair"), open("zidane_garment_finish"));
    // v29b was painted on top of the accepted gloves: the gloves are untouched, the pants are not.
    let u = untouched_on_body(&g5, &v29b);
    assert!(u.iter().any(|p| p == "gloves"), "untouched: {u:?}");
    assert!(!u.iter().any(|p| p == "pants"), "untouched: {u:?}");
}
