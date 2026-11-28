use serde::Serialize;
use std::collections::BTreeMap;
use wb_core::{
    geom::V3,
    preview::{PosedPrimitive, Preview},
    Model,
};

pub const DEFAULT_SAMPLES: usize = 12;
const MAX_SAMPLES: usize = 120;
const WORSE: f64 = 1.25;
const COLLAPSE: f64 = 1e-5;
const WORK_LIMIT: usize = 20_000_000;

#[derive(Serialize)]
pub struct Motion {
    pub clip: String,
    pub samples: usize,
    pub measured_edges: usize,
    pub skipped_rest_edges: usize,
    pub worsened_edges: usize,
    pub newly_collapsed_edges: usize,
    worsening_factor: f64,
    pub peak: Option<Peak>,
}

#[derive(Serialize)]
pub struct Peak {
    pub time: f32,
    pub mesh: usize,
    instance: usize,
    pub triangle: usize,
    vertices: [u32; 2],
    before_ratio: f64,
    after_ratio: f64,
    pub factor: f64,
}

struct Edge {
    vertices: [u32; 2],
    triangle: usize,
    rest: [f64; 2],
    worse: bool,
    collapsed: bool,
}

fn distance(a: V3, b: V3) -> f64 {
    a.into_iter()
        .zip(b)
        .map(|(a, b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum::<f64>()
        .sqrt()
}

fn length(points: &[V3], [a, b]: [u32; 2]) -> f64 {
    distance(points[a as usize], points[b as usize])
}

fn severity(ratio: f64) -> f64 {
    ratio.max(1.0 / ratio.max(COLLAPSE))
}

fn paired(a: &[PosedPrimitive], b: &[PosedPrimitive]) -> Result<(), String> {
    if a.len() != b.len() || a.iter().zip(b).any(|(a, b)| a.mesh != b.mesh) {
        return Err("The shape edit did not preserve the preview's primitive instances".into());
    }
    Ok(())
}

pub fn sample_count(value: Option<&str>) -> Result<usize, String> {
    let count = value
        .map(str::parse::<usize>)
        .transpose()
        .map_err(|_| "Review samples must be an integer from 2 to 120")?
        .unwrap_or(DEFAULT_SAMPLES);
    if !(2..=MAX_SAMPLES).contains(&count) {
        return Err("Review samples must be between 2 and 120".into());
    }
    Ok(count)
}

pub fn analyze(
    before: &Model,
    after: &Model,
    clip: &str,
    samples: usize,
) -> Result<Motion, String> {
    let mut choices = before
        .clips
        .iter()
        .enumerate()
        .filter(|(_, name)| name.as_str() == clip);
    let clip_index = choices
        .next()
        .map(|(i, _)| i)
        .ok_or_else(|| format!("No clip named {clip:?}"))?;
    if choices.next().is_some() || before.clips != after.clips {
        return Err("Motion review needs a unique clip name shared by both models".into());
    }
    let animated_before = Preview::new(before, Some(clip_index))?;
    let animated_after = Preview::new(after, Some(clip_index))?;
    let duration = animated_before.duration();
    if !duration.is_finite() || duration <= 0.0 || duration != animated_after.duration() {
        return Err("Motion review needs matching clips with a positive duration".into());
    }
    let rest_before = Preview::new(before, None)?.pose(0.0)?;
    let rest_after = Preview::new(after, None)?.pose(0.0)?;
    paired(&rest_before, &rest_after)?;
    let mut motion = Motion {
        clip: clip.to_owned(),
        samples,
        measured_edges: 0,
        skipped_rest_edges: 0,
        worsened_edges: 0,
        newly_collapsed_edges: 0,
        worsening_factor: WORSE,
        peak: None,
    };
    let vertex_work = rest_before
        .iter()
        .map(|part| before.meshes[part.mesh].pos.len())
        .fold(0usize, usize::saturating_add);
    let (lo, hi) = wb_core::render::bounds(before);
    let min_length = (distance(lo, hi) * 1e-5).max(1e-9);
    let mut edges = Vec::with_capacity(rest_before.len());
    for (a, b) in rest_before.iter().zip(&rest_after) {
        let original = &before.meshes[a.mesh];
        let edited = &after.meshes[a.mesh];
        let moved: Vec<_> = original
            .pos
            .iter()
            .zip(&edited.pos)
            .map(|(a, b)| a != b)
            .collect();
        let mut unique = BTreeMap::new();
        for (idx, tri) in original.tris.iter().enumerate() {
            for k in 0..3 {
                let [a, b] = [tri[k], tri[(k + 1) % 3]];
                if moved[a as usize] || moved[b as usize] {
                    unique.entry([a.min(b), a.max(b)]).or_insert(idx);
                }
            }
        }
        let mut part_edges = Vec::new();
        if !unique.is_empty() {
            let a: Vec<_> = a.positions(&original.pos).collect();
            let b: Vec<_> = b.positions(&edited.pos).collect();
            for (vertices, triangle) in unique {
                let rest = [length(&a, vertices), length(&b, vertices)];
                if rest.iter().any(|v| !v.is_finite()) {
                    return Err("Motion review found a non-finite rest edge".into());
                }
                if rest.iter().any(|&v| v <= min_length) {
                    motion.skipped_rest_edges += 1;
                } else {
                    part_edges.push(Edge {
                        vertices,
                        triangle,
                        rest,
                        worse: false,
                        collapsed: false,
                    });
                }
            }
        }
        motion.measured_edges += part_edges.len();
        edges.push(part_edges);
    }
    if samples.saturating_mul(vertex_work.saturating_add(motion.measured_edges)) > WORK_LIMIT {
        return Err("Motion review has too many vertices or samples for one pass".into());
    }
    if motion.measured_edges == 0 {
        return Ok(motion);
    }
    for frame in 0..samples {
        let time = duration * (frame as f32 / samples as f32);
        let posed_before = animated_before.pose(time)?;
        let posed_after = animated_after.pose(time)?;
        paired(&posed_before, &rest_before)?;
        paired(&posed_before, &posed_after)?;
        for (instance, ((a, b), list)) in posed_before
            .iter()
            .zip(&posed_after)
            .zip(&mut edges)
            .enumerate()
        {
            if list.is_empty() {
                continue;
            }
            let original: Vec<_> = a.positions(&before.meshes[a.mesh].pos).collect();
            let edited: Vec<_> = b.positions(&after.meshes[b.mesh].pos).collect();
            for edge in list {
                let original = length(&original, edge.vertices) / edge.rest[0];
                let edited = length(&edited, edge.vertices) / edge.rest[1];
                if !original.is_finite() || !edited.is_finite() {
                    return Err("Motion review found a non-finite posed edge".into());
                }
                let factor = severity(edited) / severity(original);
                edge.worse |= factor >= WORSE;
                edge.collapsed |= edited <= COLLAPSE && original > COLLAPSE;
                if motion.peak.as_ref().is_none_or(|peak| factor > peak.factor) {
                    motion.peak = Some(Peak {
                        time,
                        mesh: a.mesh,
                        instance,
                        triangle: edge.triangle,
                        vertices: edge.vertices,
                        before_ratio: original,
                        after_ratio: edited,
                        factor,
                    });
                }
            }
        }
    }
    motion.worsened_edges = edges.iter().flatten().filter(|edge| edge.worse).count();
    motion.newly_collapsed_edges = edges.iter().flatten().filter(|edge| edge.collapsed).count();
    Ok(motion)
}
