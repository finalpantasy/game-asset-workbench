//! A bounded, regularized inverse warp from the rendered silhouette into the painted view.
use super::{Img, Registration};
use serde_json::{json, Value};
use std::collections::VecDeque;

pub struct LocalWarp {
    grid: Vec<[f32; 2]>,
    cols: usize,
    rows: usize,
    dx: f32,
    dy: f32,
}

impl LocalWarp {
    /// Guide-space position before the similarity transform and paint-size scaling.
    pub fn map(&self, x: f32, y: f32) -> (f32, f32) {
        let u = (x / self.dx).clamp(0., self.cols as f32 - 1.);
        let v = (y / self.dy).clamp(0., self.rows as f32 - 1.);
        let (i, j) = (u.floor() as usize, v.floor() as usize);
        let (a, b) = (u.fract(), v.fract());
        let (k, l) = ((i + 1).min(self.cols - 1), (j + 1).min(self.rows - 1));
        let [m, n, p, q] = [
            self.grid[j * self.cols + i],
            self.grid[j * self.cols + k],
            self.grid[l * self.cols + i],
            self.grid[l * self.cols + k],
        ];
        let delta = |d| (1. - b) * (m[d] * (1. - a) + n[d] * a) + b * (p[d] * (1. - a) + q[d] * a);
        (x + delta(0), y + delta(1))
    }

    fn min_jacobian(&self) -> f32 {
        let mut lo = f32::INFINITY;
        for y in 0..self.rows - 1 {
            for x in 0..self.cols - 1 {
                let i = y * self.cols + x;
                let a = self.grid[i];
                let b = self.grid[i + 1];
                let c = self.grid[i + self.cols];
                let d = self.grid[i + self.cols + 1];
                for (edge_x, edge_y) in [
                    (sub(b, a), sub(c, a)),
                    (sub(b, a), sub(d, b)),
                    (sub(d, c), sub(c, a)),
                    (sub(d, c), sub(d, b)),
                ] {
                    let j = (1. + edge_x[0] / self.dx) * (1. + edge_y[1] / self.dy)
                        - edge_y[0] * edge_x[1] / (self.dx * self.dy);
                    lo = lo.min(j);
                }
            }
        }
        lo
    }
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

/// Use alpha if the painter supplied a cutout. For opaque images, flood a uniform background
/// inward from the border. Callers can supply a hand mask for composited or busy backgrounds.
pub fn foreground(paint: &Img) -> Result<(Vec<bool>, &'static str), String> {
    let (w, h) = (paint.w, paint.h);
    let alpha: Vec<bool> = paint.rgba.chunks_exact(4).map(|p| p[3] >= 128).collect();
    if alpha.iter().any(|&b| !b) && alpha.iter().any(|&b| b) {
        return Ok((alpha, "paint alpha"));
    }
    let mut border: Vec<usize> = (0..w).chain((h - 1) * w..h * w).collect();
    for y in 1..h.saturating_sub(1) {
        border.extend([y * w, y * w + w - 1]);
    }
    let rgb: [f32; 3] = std::array::from_fn(|c| {
        let mut v: Vec<u8> = border.iter().map(|&i| paint.rgba[4 * i + c]).collect();
        v.sort_unstable();
        v[v.len() / 2] as f32
    });
    let d2 = |i: usize| {
        (0..3)
            .map(|c| (paint.rgba[i * 4 + c] as f32 - rgb[c]).powi(2))
            .sum::<f32>()
    };
    if 10 * border.iter().filter(|&&i| d2(i) <= 18.0f32.powi(2)).count() < 9 * border.len() {
        return Err("local warp needs a transparent cutout, a uniform painted background, or --paint-mask VIEW=MASK.png".into());
    }
    let mut inside = vec![true; w * h];
    let mut todo = VecDeque::new();
    let add = |i: usize, m: &mut [bool], q: &mut VecDeque<usize>| {
        if m[i] && d2(i) <= 28.0f32.powi(2) {
            m[i] = false;
            q.push_back(i);
        }
    };
    for i in border {
        add(i, &mut inside, &mut todo);
    }
    while let Some(i) = todo.pop_front() {
        if i % w > 0 {
            add(i - 1, &mut inside, &mut todo);
        }
        if i % w + 1 < w {
            add(i + 1, &mut inside, &mut todo);
        }
        if i >= w {
            add(i - w, &mut inside, &mut todo);
        }
        if i + w < w * h {
            add(i + w, &mut inside, &mut todo);
        }
    }
    Ok((inside, "paint background"))
}

#[derive(Clone, Copy)]
struct Edge {
    p: [f32; 2],
    n: [f32; 2],
}

fn contour(m: &[bool], w: usize, h: usize) -> Vec<Edge> {
    let on = |x: i32, y: i32| -> i32 {
        i32::from(
            x >= 0
                && y >= 0
                && (x as usize) < w
                && (y as usize) < h
                && m[y as usize * w + x as usize],
        )
    };
    let mut result = Vec::new();
    for (i, &inside) in m.iter().enumerate() {
        if !inside {
            continue;
        }
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        if on(x - 1, y) + on(x + 1, y) + on(x, y - 1) + on(x, y + 1) == 4 {
            continue;
        }
        let (mut nx, mut ny) = (0, 0);
        for d in -2..=2 {
            nx += on(x - 2, y + d) - on(x + 2, y + d);
            ny += on(x + d, y - 2) - on(x + d, y + 2);
        }
        let n = ((nx * nx + ny * ny) as f32).sqrt().max(1.);
        result.push(Edge {
            p: [x as f32 + 0.5, y as f32 + 0.5],
            n: [nx as f32 / n, ny as f32 / n],
        });
    }
    result
}

fn correspond(a: &[Edge], b: &[Edge], w: usize, h: usize, reach: f32) -> Vec<([f32; 2], [f32; 2])> {
    let tile = ((w.min(h) as f32 / 27.).round() as usize).max(4);
    let search = (reach / tile as f32).ceil() as usize;
    let (cols, rows) = (w.div_ceil(tile), h.div_ceil(tile));
    let cell = |p: [f32; 2]| {
        (
            (p[0] as usize / tile).min(cols - 1),
            (p[1] as usize / tile).min(rows - 1),
        )
    };
    let mut src = vec![Vec::new(); cols * rows];
    for e in b {
        let (i, j) = cell(e.p);
        src[j * cols + i].push(*e);
    }
    let mut dst: Vec<Option<(f32, Edge)>> = vec![None; cols * rows];
    for e in a {
        let (i, j) = cell(e.p);
        let center = [
            (i as f32 + 0.5) * tile as f32,
            (j as f32 + 0.5) * tile as f32,
        ];
        let d = sub(center, e.p).map(|v| v * v).iter().sum();
        let slot = &mut dst[j * cols + i];
        if slot.is_none_or(|(old, _)| d < old) {
            *slot = Some((d, *e));
        }
    }
    let mut found = Vec::new();
    for (_, e) in dst.into_iter().flatten() {
        let (cx, cy) = cell(e.p);
        let mut best = None;
        for y in cy.saturating_sub(search)..=(cy + search).min(rows - 1) {
            for x in cx.saturating_sub(search)..=(cx + search).min(cols - 1) {
                for other in &src[y * cols + x] {
                    let delta = sub(other.p, e.p);
                    let d2 = delta.iter().map(|v| v * v).sum::<f32>();
                    let align = e.n[0] * other.n[0] + e.n[1] * other.n[1];
                    if d2 > reach * reach || align < 0.25 {
                        continue;
                    }
                    let score = d2 * (2.0 - align) + (1.0 - align) * 2.0;
                    if best.is_none_or(|(d, _)| score < d) {
                        best = Some((score, delta));
                    }
                }
            }
        }
        if let Some((_, delta)) = best {
            found.push((e.p, delta));
        }
    }
    found
}

fn kernel(a: [f64; 2], b: [f64; 2]) -> f64 {
    let s = (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
    if s > 1e-20 {
        s * s.ln()
    } else {
        0.
    }
}

fn thin_plate(
    controls: &[([f32; 2], [f32; 2])],
    w: usize,
    h: usize,
    reach: f32,
) -> Option<LocalWarp> {
    let scale = 1.0 / w.max(h) as f64;
    let normalize = |p: [f32; 2]| p.map(|v| v as f64 * scale);
    let pts: Vec<_> = controls.iter().map(|&(p, _)| normalize(p)).collect();
    let n = pts.len();
    let cols = n + 5;
    let mut mat = vec![vec![0.; cols]; n + 3];
    for i in 0..n {
        for j in 0..n {
            mat[i][j] = kernel(pts[i], pts[j]);
        }
        mat[i][i] += 0.00009;
        for (j, value) in [1., pts[i][0], pts[i][1]].into_iter().enumerate() {
            mat[i][n + j] = value;
            mat[n + j][i] = value;
        }
        mat[i][n + 3] = controls[i].1[0] as f64;
        mat[i][n + 4] = controls[i].1[1] as f64;
    }
    for i in 0..n + 3 {
        let pivot = (i..n + 3).max_by(|&p, &q| mat[p][i].abs().total_cmp(&mat[q][i].abs()))?;
        if mat[pivot][i].abs() < 1e-11 {
            return None;
        }
        mat.swap(i, pivot);
        let d = mat[i][i];
        for v in &mut mat[i][i..] {
            *v /= d;
        }
        for j in (i + 1)..n + 3 {
            let a = mat[j][i];
            for k in i..cols {
                mat[j][k] -= a * mat[i][k];
            }
        }
    }
    let mut weights = vec![[0.; 2]; n + 3];
    for i in (0..n + 3).rev() {
        for c in 0..2 {
            weights[i][c] = mat[i][n + 3 + c]
                - (i + 1..n + 3)
                    .map(|j| mat[i][j] * weights[j][c])
                    .sum::<f64>();
        }
    }
    let tick = (w.min(h) / 112).clamp(3, 12);
    let (cols, rows) = (w.div_ceil(tick) + 1, h.div_ceil(tick) + 1);
    let (dx, dy) = (w as f32 / (cols - 1) as f32, h as f32 / (rows - 1) as f32);
    let mut grid = Vec::with_capacity(cols * rows);
    for y in 0..rows {
        for x in 0..cols {
            let p = normalize([x as f32 * dx, y as f32 * dy]);
            let mut d = std::array::from_fn::<_, 2, _>(|c| {
                weights[n][c] + weights[n + 1][c] * p[0] + weights[n + 2][c] * p[1]
            });
            for (&q, m) in pts.iter().zip(&weights) {
                let s = kernel(p, q);
                for c in 0..2 {
                    d[c] += m[c] * s;
                }
            }
            let scl = (reach as f64 / d[0].hypot(d[1]).max(1e-8)).min(1.);
            grid.push(d.map(|v| (v * scl) as f32));
        }
    }
    Some(LocalWarp {
        grid,
        cols,
        rows,
        dx,
        dy,
    })
}

pub fn fit(
    target: &[bool],
    painted: &[bool],
    paint_size: [usize; 2],
    reg: &Registration,
    reach: f32,
) -> Result<(Option<LocalWarp>, Value), String> {
    let (w, h) = (reg.w, reg.h);
    let [pw, ph] = paint_size;
    if target.len() != w * h
        || painted.len() != pw * ph
        || w < 8
        || h < 8
        || !reach.is_finite()
        || reach < 1.0
        || reach > (w.min(h) as f32 * 0.22).max(1.)
    {
        return Err("invalid local warp mask, guide size or displacement limit".into());
    }
    let test = |x, y| {
        let (px, py) = reg.apply(x, y);
        let (px, py) = (px * reg.k, py * reg.k);
        px >= 0.
            && py >= 0.
            && px < pw as f32
            && py < ph as f32
            && painted[py as usize * pw + px as usize]
    };
    let global: Vec<bool> = (0..w * h)
        .map(|i| test((i % w) as f32 + 0.5, (i / w) as f32 + 0.5))
        .collect();
    let a = contour(target, w, h);
    let b = contour(&global, w, h);
    let score = |warp: Option<&LocalWarp>| {
        let mut count = (0u64, 0u64);
        for (i, &goal) in target.iter().enumerate() {
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let found = warp.map_or(global[i], |map| {
                let (u, v) = map.map(x, y);
                test(u, v)
            });
            count.0 += u64::from(goal && found);
            count.1 += u64::from(goal || found);
        }
        count.0 as f64 / count.1.max(1) as f64
    };
    let before = score(None);
    if before < 0.25 || a.len() < 12 || b.len() < 12 {
        return Err(format!("guide and paint silhouettes have too little overlap (IoU {before:0.3}); check the paint mask or similarity registration"));
    }
    let mut controls = correspond(&a, &b, w, h, reach);
    let matches = controls.len();
    if matches < 6 || before >= 0.9999 {
        return Ok((
            None,
            json!({"applied": false, "controls": matches, "iou_before": before, "iou_after": before,
                                 "reason": if before >= 0.9999 {"silhouette already aligned"} else {"too few contour correspondences"}}),
        ));
    }
    // Keep frame edges anchored while allowing the moving silhouette room inside the picture.
    for y in [0., h as f32 * 0.5, h as f32] {
        for x in [0., w as f32 * 0.5, w as f32] {
            if x == w as f32 * 0.5 && y == h as f32 * 0.5 {
                continue;
            }
            controls.push(([x, y], [0., 0.]));
        }
    }
    let Some(mut warp) = thin_plate(&controls, w, h, reach) else {
        return Ok((
            None,
            json!({"applied": false, "controls": matches, "iou_before": before, "iou_after": before,
                                 "reason": "thin-plate fit was singular"}),
        ));
    };
    let mut jacobian = warp.min_jacobian();
    let mut strength = 1.0;
    // A good contour fit can still compress an adjacent grid cell too far.
    // Back off the displacement before deciding whether to keep the global fit.
    for _ in 0..4 {
        if jacobian > 0.16 {
            break;
        }
        for displacement in &mut warp.grid {
            *displacement = displacement.map(|d| d * 0.75);
        }
        strength *= 0.75;
        jacobian = warp.min_jacobian();
    }
    let candidate = score(Some(&warp));
    let ok = candidate > before + 0.0002 && jacobian > 0.16;
    let stats = json!({"applied": ok, "algorithm": "bounded thin-plate spline", "controls": matches,
                      "iou_before": before, "iou_after": if ok {candidate} else {before},
                      "candidate_iou": candidate, "minimum_jacobian": jacobian, "displacement_scale": strength,
                      "max_displacement_px": reach,
                      "reason": if ok { "improved contour alignment" } else if jacobian <= 0.16 { "local warp would fold" } else { "local fit did not improve mask overlap" }});
    Ok((ok.then_some(warp), stats))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_two_local_displacements_without_moving_the_frame() {
        let (w, h) = (160, 160);
        let mut target = vec![false; w * h];
        let mut source = target.clone();
        for y in 36..124 {
            // Expand one side at the top and shrink the other side at the bottom.
            let offset =
                (8.0 * ((y as f32 - 36.0) / 88.0 * std::f32::consts::TAU).sin()).round() as i32;
            for x in 43..114 {
                target[y * w + x] = true;
            }
            for x in (43 + offset)..(114 + offset / 2) {
                source[y * w + x as usize] = true;
            }
        }
        let reg = Registration::identity(w, h, 1.);
        let (warp, report) = fit(&target, &source, [w, h], &reg, 12.).unwrap();
        assert!(warp.is_some(), "{report}");
        assert!(
            report["iou_after"].as_f64().unwrap() > report["iou_before"].as_f64().unwrap() + 0.04,
            "{report}"
        );
        let (x, y) = warp.unwrap().map(0., 0.);
        assert!(x.abs() < 0.2 && y.abs() < 0.2);
    }
}
