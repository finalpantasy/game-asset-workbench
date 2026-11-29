//! The shared hair-review cameras used by defects and closelook.
use wb_core::analysis::Parts;
use wb_core::defects::Keep;
use wb_core::geom::{add, bounds, cross, dot, len, lerp, norm, scale, sub, V3};
use wb_core::golden::{self, Kind, Shot, View};
use wb_core::perceptual::Rgb;
use wb_core::render::{Camera, Filter, Options};
use wb_core::{render, Model, Texture};

pub const CAMERAS: [(&str, &str); 5] = [
    ("macro_under_chin", "Under chin"),
    ("macro_behind_ear_l", "Behind left ear"),
    ("macro_behind_ear_r", "Behind right ear"),
    ("macro_inner_bang", "Inside bangs"),
    ("macro_top_v_part", "Top V part"),
];

fn mean(points: impl Iterator<Item = V3>) -> Option<V3> {
    let (sum, n) = points.fold(([0.; 3], 0u32), |(s, n), p| (add(s, p), n + 1));
    (n > 0).then(|| scale(sum, 1. / n as f32))
}

pub fn views(model: &Model, keep: &Keep, parts: Option<&Parts>) -> Vec<(View, Kind)> {
    let idle = model.clips.iter().position(|c| c == "idle");
    let pose = model.posed(idle, 0.);
    let (body_lo, body_hi) = render::bounds(model);
    let points: Vec<_> = model
        .meshes
        .iter()
        .zip(keep)
        .zip(&pose)
        .flat_map(|((m, selected), p)| {
            m.tris
                .iter()
                .zip(selected)
                .filter(|(_, &on)| on)
                .flat_map(move |(t, _)| t.map(|v| p[v as usize]))
        })
        .collect();
    if points.len() < 3 {
        return Vec::new();
    }
    let (lo, hi) = bounds(points.iter());
    let center = lerp(lo, hi, 0.5);
    let span = sub(hi, lo).into_iter().fold(0.0, f32::max).max(0.001);
    let body_span = len(sub(body_hi, body_lo));
    let body = lerp(body_lo, body_hi, 0.5);
    let up = norm(sub(center, body));
    let up = if dot(up, [0., 1., 0.]) > 0.75 && span < 0.85 * body_span {
        up
    } else {
        [0., 1., 0.]
    };
    let face = parts.and_then(|parts| {
        let face_id = parts.id_by_name("face")?;
        mean(
            model
                .meshes
                .iter()
                .zip(&pose)
                .enumerate()
                .filter(|(_, (m, _))| {
                    !m.name.starts_with("battle_model") && !m.name.starts_with("field_model")
                })
                .flat_map(|(mi, (m, p))| {
                    let labels = parts.triangle_parts(model, mi);
                    m.tris
                        .iter()
                        .zip(labels)
                        .filter(move |(_, id)| *id == face_id)
                        .flat_map(move |(t, _)| t.map(|v| p[v as usize]))
                })
                .filter(|&p| len(sub(p, center)) < span * 0.8),
        )
    });
    let sign = face.map_or([0., 0., -1.], |p| sub(p, center));
    let direction = norm(sub(sign, scale(up, dot(up, sign))));
    let front = if len(direction) > 0.5 {
        direction
    } else {
        [0., 0., -1.]
    };
    let right = norm(cross(up, front));
    let face = face.unwrap_or_else(|| {
        add(
            center,
            scale(add(scale(front, 0.16), scale(up, -0.17)), span),
        )
    });
    let offset = |at, lateral, raise, advance| {
        add(
            at,
            scale(
                add(
                    add(scale(right, lateral), scale(up, raise)),
                    scale(front, advance),
                ),
                span,
            ),
        )
    };
    let look = |front_weight, side_weight, up_weight| {
        norm(add(
            add(scale(front, front_weight), scale(right, side_weight)),
            scale(up, up_weight),
        ))
    };
    let settings = [
        (
            offset(face, 0., -0.12, 0.10),
            look(0.55, 0.10, -0.84),
            0.36,
            true,
        ),
        (
            offset(face, -0.29, 0.02, -0.22),
            look(-0.49, -0.86, -0.22),
            0.28,
            false,
        ),
        (
            offset(face, 0.29, 0.02, -0.22),
            look(-0.49, 0.86, -0.22),
            0.28,
            false,
        ),
        (
            offset(face, 0., 0.19, 0.12),
            look(0.67, 0.16, -0.54),
            0.31,
            true,
        ),
        (
            offset(center, 0., 0.17, 0.03),
            norm([front[0] * 0.024, 1., front[2] * 0.024]),
            0.44,
            false,
        ),
    ];
    CAMERAS
        .iter()
        .zip(settings)
        .map(|(&(name, _), (target, ray, half, perspective))| {
            let fov_y = if perspective { 41f32 } else { 30f32 }.to_radians();
            let ortho_half = half * span;
            let dist = if perspective {
                ortho_half / (fov_y * 0.5).tan()
            } else {
                span * 5.
            };
            let cam = Camera {
                yaw: ray[0].atan2(ray[2]),
                pitch: ray[1].clamp(-0.9999, 0.9999).asin(),
                target,
                dist,
                fov_y,
                ortho: !perspective,
                ortho_half,
            };
            (
                View {
                    name: name.to_owned(),
                    cam,
                    clip: idle.map(|i| model.clips[i].clone()),
                    time: 0.,
                    kinds: vec![Kind::Close],
                },
                Kind::Close,
            )
        })
        .collect()
}

/// A rigid donor with no idle pose is still reviewable from the reference's macro cameras.
pub fn view_for_model(view: &View, model: &Model) -> View {
    let mut result = view.clone();
    if view.name.starts_with("macro_") {
        result.clip = model.clips.iter().find(|c| c.as_str() == "idle").cloned();
    }
    result
}

pub fn render_view(
    model: &Model,
    tex: &[Option<Texture>],
    view: &View,
    size: Kind,
) -> Option<Shot> {
    if !view.name.starts_with("macro_") {
        return golden::render_view(model, tex, view, size);
    }
    let px = golden::LARGE_SIZE;
    let pose = model.posed(
        view.clip
            .as_ref()
            .and_then(|c| model.clips.iter().position(|n| n == c)),
        view.time,
    );
    let under_chin = view.name == CAMERAS[0].0;
    let head_bones: Vec<bool> = model
        .joint_names
        .iter()
        .map(|name| wb_core::pattern::classify(name).0 == wb_core::pattern::Part::Head)
        .collect();
    let has_head = head_bones.contains(&true);
    let keep = |mi: usize, ti: usize| {
        let mesh = &model.meshes[mi];
        if mesh.name.starts_with("battle_model") || mesh.name.starts_with("field_model") {
            return false;
        }
        if !under_chin {
            return true;
        }
        if has_head {
            return head_bones
                .get(model.triangle_joint(mi, ti))
                .copied()
                .unwrap_or(false)
                || crate::graftcmd::is_hair(&mesh.name)
                || (mesh.name == "mesh2" && model.atlas_name(mi).starts_with("98_2"));
        }
        let average = mesh.tris[ti]
            .iter()
            .map(|&v| pose[mi][v as usize][1])
            .sum::<f32>()
            / 3.;
        average > view.cam.target[1] - 0.6 * view.cam.ortho_half
    };
    let o = Options {
        cam: view.cam,
        w: px,
        h: px,
        background: (golden::BACKGROUND, golden::BACKGROUND),
        filter: Filter::Smooth,
        positions: Some(&pose),
    };
    let f = render::render_masked(model, tex, &o, &|_, _| None, Some(&keep));
    Some(Shot {
        rgb: Rgb::from_rgba8(px, px, &f.rgba, golden::BACKGROUND),
        pick: f.pick,
    })
}
