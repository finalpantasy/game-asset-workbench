//! `gaw locks`: measures the hair locks a person actually sees on card hair, as numbers a builder
//! can sweep. Card hair draws its locks with the texture's alpha, so the card outline is not the
//! lock. This command takes the hair tool's flow and strand coordinates (u across, v root to tip,
//! model units), rasterizes every chart in (u, v), keeps the cells whose stock alpha passes the
//! cutout, and splits each row of visible cells into runs. A run is one lock's cross-section; runs
//! that overlap from one row to the next are the same lock, and a run that splits starts child
//! locks (the separate spikes of one card). Per lock it writes the centerline in model space with
//! the visible width, the card normal and the strand coordinate at every row (locks.json), plus
//! every visible cell's position (visible.bin, f32 xyz) for scoring a rebuild against stock.
use crate::Args;
use serde_json::{json, Value};
use std::path::PathBuf;
use wb_core::analysis::Parts;
use wb_core::hair::{self, Flow, FlowOpts, HairSet, Root, Select, Sheet, V3};
use wb_core::{Model, Texture};

pub const LOCKS_USAGE: &str = "  gaw locks FILE.glb --out-dir NEW_DIR [--part hair] [--sheet 98_0] [--mesh NAME] [--cell F] [--alpha-cut 0.5]
      Measures the locks a person sees on card hair: the stock alpha cut inside the hair tool's strand
      coordinates, split into runs per row, tracked root to tip, split where a card's cutout splits into
      spikes. Writes OUT/locks.json (per lock: parent, chart, rows of {p, n, w, u, v, a, b, x, u0, u1} in
      model space; w = visible width along the surface, a/b = run ends, x = 9 surface points across the
      run, u0/u1 = the strand coordinate of the run's first and last cell centers;
      plus a head frame: up from body center to hair, front from hair to face) and OUT/visible.bin (f32 xyz per visible cell) for `tools/lockkit` to build
      and score swept locks in Blender. Flow flags as `hair` (defaults are the w0c recipe: --paint-weight
      0.6 --paint-strong 0.95 --paint-strong-deg 40). --cell is the raster step in model units (default
      the hair's size / 500); --min-rows drops locks shorter than that many rows (default 4).";

fn num<T: std::str::FromStr>(args: &Args, k: &str, default: T) -> Result<T, String> {
    match args.opt(k) {
        Some(s) => s.parse().map_err(|_| format!("{k} {s}: not a number")),
        None => Ok(default),
    }
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// One visible run of cells in one row.
struct Run {
    i0: usize,
    i1: usize,
    lock: usize,
}

struct Lock {
    parent: Option<usize>,
    chart: usize,
    rows: Vec<Value>,
}

pub fn locks_cmd(args: &Args) -> Result<(), String> {
    let t0 = std::time::Instant::now();
    let input = args.0.first().filter(|a| !a.starts_with("--")).map(PathBuf::from).ok_or("locks needs an input GLB first")?;
    let out = PathBuf::from(args.opt("--out-dir").ok_or("locks needs --out-dir NEW_FOLDER")?);
    if out.exists() && std::fs::read_dir(&out).map_err(|e| e.to_string())?.next().is_some() {
        return Err(format!("{} is not empty; pick a new folder", out.display()));
    }
    let model = Model::open(&input)?;
    let sheet_name = args.opt("--sheet").unwrap_or("98_0");
    let image = model.images.iter().position(|i| i.name.trim_end_matches(".png") == sheet_name).ok_or(format!("no image named {sheet_name}"))?;
    let mesh = match args.opt("--mesh") {
        Some(n) => model.meshes.iter().position(|m| m.name == n).ok_or(format!("no mesh named {n}"))?,
        None => (0..model.meshes.len()).filter(|&i| model.meshes[i].image == Some(image)).max_by_key(|&i| model.meshes[i].tris.len()).ok_or(format!("no mesh uses {sheet_name}"))?,
    };
    let part = args.opt("--part").unwrap_or("hair");
    let parts = Parts::load(&args.parts_dir())?;
    let id = parts.id_by_name(part).ok_or(format!("no part named {part}"))?;
    let sel = Select::Mask(parts.triangle_parts(&model, mesh).iter().map(|&p| p == id).collect());
    let hs = HairSet::build(&model, mesh, &sel)?;
    let root = Root::auto(&hs);
    let tex = Texture::decode(&model.images[image].bytes)?;
    let stock = Sheet { w: tex.w, h: tex.h, rgba: &tex.rgba };
    let (blo, bhi) = hs.bounds();
    let span = (0..3).map(|k| bhi[k] - blo[k]).fold(0.0, f64::max);
    let fo = FlowOpts { root, paint_weight: num(args, "--paint-weight", 0.6)?, smooth_iters: num(args, "--smooth", 100)?, part_angle: num(args, "--part-angle", 70.0)? };
    let gf = hair::GlobalFlow { couple: num(args, "--couple", 0.5)?, couple_radius: num(args, "--couple-radius", span / 30.0)?, comb: Vec::new(), tip_flip: args.flag("--tip-flip"), paint_strong: num(args, "--paint-strong", 0.95)?, paint_strong_deg: num(args, "--paint-strong-deg", 40.0)? };
    let (mut fl, _): (Flow, _) = hair::flow_global(&model, &hs, &stock, &fo, &gf);
    let root = fo.root;
    hair::split_at_root_plane(&hs, &mut fl, &root);
    let pr = hair::param(&hs, &fl, &root);
    let (charts, _) = hair::charts(&hs, &fl, &pr, span / 600.0);
    let cell: f64 = num(args, "--cell", span / 500.0)?;
    let cut = 255.0 * num(args, "--alpha-cut", 0.5)?;
    let min_rows: usize = num(args, "--min-rows", 4)?;
    println!(
        "[{:5.1} s] {}: mesh {} ({}), {} hair triangles, {} card groups, {} flow regions, {} charts, hair size {:.3}, cell {:.4}",
        t0.elapsed().as_secs_f64(), input.display(), mesh, model.meshes[mesh].name, hs.tris.len(), hs.nlocks, fl.region_lock.len(), charts.len(), span, cell
    );

    let mut locks: Vec<Lock> = Vec::new();
    let mut visible: Vec<f32> = Vec::new();
    let (mut cells_in, mut cells_vis) = (0usize, 0usize);
    for (ci, ch) in charts.iter().enumerate() {
        let nu = (((ch.hi[0] - ch.lo[0]) / cell).ceil() as usize).max(1);
        let nv = (((ch.hi[1] - ch.lo[1]) / cell).ceil() as usize).max(1);
        // Per cell: (triangle, barycentric) of the chart triangle under the cell center.
        let mut at: Vec<Option<(usize, [f64; 3])>> = vec![None; nu * nv];
        for &t in &ch.tris {
            let p = pr.uv[t];
            let lo_u = p.iter().map(|q| q[0]).fold(f64::MAX, f64::min);
            let hi_u = p.iter().map(|q| q[0]).fold(f64::MIN, f64::max);
            let lo_v = p.iter().map(|q| q[1]).fold(f64::MAX, f64::min);
            let hi_v = p.iter().map(|q| q[1]).fold(f64::MIN, f64::max);
            let i0 = (((lo_u - ch.lo[0]) / cell).floor().max(0.0)) as usize;
            let i1 = ((((hi_u - ch.lo[0]) / cell).ceil()) as usize).min(nu);
            let j0 = (((lo_v - ch.lo[1]) / cell).floor().max(0.0)) as usize;
            let j1 = ((((hi_v - ch.lo[1]) / cell).ceil()) as usize).min(nv);
            for j in j0..j1 {
                for i in i0..i1 {
                    let c = [ch.lo[0] + (i as f64 + 0.5) * cell, ch.lo[1] + (j as f64 + 0.5) * cell];
                    if let Some(b) = hair::bary2(p, c) {
                        if b.iter().all(|&x| x >= -1e-9) && at[j * nu + i].is_none() {
                            at[j * nu + i] = Some((t, b));
                        }
                    }
                }
            }
        }
        let pos_of = |t: usize, b: [f64; 3]| -> V3 {
            let c = hs.corners(t);
            std::array::from_fn(|k| b[0] * c[0][k] + b[1] * c[1][k] + b[2] * c[2][k])
        };
        let vis: Vec<bool> = at
            .iter()
            .map(|a| match a {
                Some((t, b)) => {
                    let q = hair::tri_uv(&model, &hs, *t);
                    let (u, v) = (b[0] * q[0][0] + b[1] * q[1][0] + b[2] * q[2][0], b[0] * q[0][1] + b[1] * q[1][1] + b[2] * q[2][1]);
                    stock.bilinear(u, v)[3] >= cut
                }
                None => false,
            })
            .collect();
        cells_in += at.iter().filter(|a| a.is_some()).count();
        for (k, a) in at.iter().enumerate() {
            if let (Some((t, b)), true) = (a, vis[k]) {
                cells_vis += 1;
                let p = pos_of(*t, *b);
                visible.extend(p.iter().map(|&x| x as f32));
            }
        }
        // Rows root to tip (v grows toward the tip): runs, linked to the row before by overlap.
        let mut prev: Vec<Run> = Vec::new();
        for j in 0..nv {
            let mut runs: Vec<Run> = Vec::new();
            let mut i = 0;
            while i < nu {
                if !vis[j * nu + i] {
                    i += 1;
                    continue;
                }
                let s = i;
                while i < nu && vis[j * nu + i] {
                    i += 1;
                }
                runs.push(Run { i0: s, i1: i - 1, lock: usize::MAX });
            }
            let overlap = |a: &Run, b: &Run| (a.i1.min(b.i1) as i64 - a.i0.max(b.i0) as i64 + 1).max(0) as usize;
            for r in 0..runs.len() {
                let preds: Vec<usize> = (0..prev.len()).filter(|&q| overlap(&prev[q], &runs[r]) > 0).collect();
                let continues = preds.len() == 1 && (0..runs.len()).filter(|&s| overlap(&prev[preds[0]], &runs[s]) > 0).count() == 1;
                runs[r].lock = if continues {
                    prev[preds[0]].lock
                } else {
                    let parent = preds.iter().max_by_key(|&&q| overlap(&prev[q], &runs[r])).map(|&q| prev[q].lock);
                    locks.push(Lock { parent, chart: ci, rows: Vec::new() });
                    locks.len() - 1
                };
                let run = &runs[r];
                let mid = (run.i0 + run.i1) / 2;
                let row_cells: Vec<usize> = (run.i0..=run.i1).map(|i| j * nu + i).collect();
                let (t, b) = at[j * nu + mid].or_else(|| row_cells.iter().find_map(|&k| at[k])).unwrap();
                let p = pos_of(t, b);
                let ends = (at[j * nu + run.i0].unwrap(), at[j * nu + run.i1].unwrap());
                let (pa, pb) = (pos_of(ends.0 .0, ends.0 .1), pos_of(ends.1 .0, ends.1 .1));
                // The run across the card as 9 surface points (a split lock stays on the surface
                // of a card that curves around the head; the chord a-b does not).
                let xs: Vec<V3> = (0..9)
                    .map(|q| {
                        let i = run.i0 + ((run.i1 - run.i0) as f64 * q as f64 / 8.0).round() as usize;
                        let (t, b) = at[j * nu + i].unwrap();
                        pos_of(t, b)
                    })
                    .collect();
                let w = xs.windows(2).map(|s| hair::len(sub(s[1], s[0]))).sum::<f64>() + cell;
                let n = hs.normal(t);
                let u_mid = ch.lo[0] + ((run.i0 + run.i1 + 1) as f64 / 2.0) * cell;
                let v = ch.lo[1] + (j as f64 + 0.5) * cell;
                let r3 = |x: f64| (x * 1e5).round() / 1e5;
                locks[run.lock].rows.push(json!({
                    "p": p.map(r3), "n": n.map(r3), "w": r3(w), "u": r3(u_mid), "v": r3(v),
                    "a": pa.map(r3), "b": pb.map(r3), "tri": hs.tris[t],
                    "x": xs.iter().map(|q| q.map(r3)).collect::<Vec<_>>(),
                    "u0": r3(ch.lo[0] + (run.i0 as f64 + 0.5) * cell), "u1": r3(ch.lo[0] + (run.i1 as f64 + 0.5) * cell)
                }));
            }
            prev = runs;
        }
    }
    let kept: Vec<usize> = (0..locks.len()).filter(|&l| locks[l].rows.len() >= min_rows).collect();
    let new_id: std::collections::HashMap<usize, usize> = kept.iter().enumerate().map(|(n, &l)| (l, n)).collect();
    let lens: Vec<f64> = kept
        .iter()
        .map(|&l| {
            let pts: Vec<V3> = locks[l].rows.iter().map(|r| std::array::from_fn(|k| r["p"][k].as_f64().unwrap())).collect();
            pts.windows(2).map(|w| hair::len(sub(w[1], w[0]))).sum()
        })
        .collect();
    let out_locks: Vec<Value> = kept
        .iter()
        .zip(&lens)
        .map(|(&l, &len)| {
            // A parent dropped as too short hands its children to its own kept ancestor.
            let mut par = locks[l].parent;
            while let Some(p) = par {
                if new_id.contains_key(&p) {
                    break;
                }
                par = locks[p].parent;
            }
            json!({"id": new_id[&l], "parent": par.map(|p| new_id[&p]), "chart": locks[l].chart, "region": charts[locks[l].chart].region,
                   "card_group": charts[locks[l].chart].lock, "length": (len * 1e4).round() / 1e4, "rows": locks[l].rows})
        })
        .collect();
    // A head frame from the data, since raw FF9 mesh space is not upright: up from the body's
    // center to the hair's, front from the hair's center to the face part's.
    let centroid = |pts: &mut dyn Iterator<Item = [f32; 3]>| {
        let (mut s, mut n) = ([0.0f64; 3], 0usize);
        for p in pts {
            for k in 0..3 {
                s[k] += p[k] as f64;
            }
            n += 1;
        }
        s.map(|x| x / n.max(1) as f64)
    };
    let body = centroid(&mut model.meshes.iter().filter(|m| !m.name.starts_with("battle_model")).flat_map(|m| m.pos.iter().copied()));
    let hm = &model.meshes[mesh];
    let hair_c = centroid(&mut hs.tris.iter().flat_map(|&t| hm.tris[t].map(|v| hm.pos[v as usize])));
    let face_id = parts.id_by_name("face");
    let tp = parts.triangle_parts(&model, mesh);
    let face_c = centroid(&mut (0..hm.tris.len()).filter(|&t| Some(tp[t]) == face_id).flat_map(|t| hm.tris[t].map(|v| hm.pos[v as usize])));
    let up = hair::unit(sub(hair_c, body));
    let f0 = sub(face_c, hair_c);
    let front = hair::unit(sub(f0, hair::mul(up, hair::dot(f0, up))));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let doc = json!({
        "frame": {"up": up, "front": front, "body_center": body, "hair_center": hair_c, "face_center": face_c},
        "gaw_locks": 1, "source": input.display().to_string(), "mesh": mesh, "mesh_name": model.meshes[mesh].name,
        "part": part, "space": "glTF model space (Y up), same units as the GLB", "cell": cell, "alpha_cut": cut / 255.0,
        "bounds": [blo, bhi], "root": {"a": root.a, "b": root.b}, "visible_cells": cells_vis, "card_cells": cells_in,
        "mesh_tris": model.meshes[mesh].tris.len(), "hair_tris": hs.tris,
        "locks": out_locks
    });
    std::fs::write(out.join("locks.json"), serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let bytes: Vec<u8> = visible.iter().flat_map(|f| f.to_le_bytes()).collect();
    std::fs::write(out.join("visible.bin"), bytes).map_err(|e| e.to_string())?;
    let mut ls = lens.clone();
    ls.sort_by(f64::total_cmp);
    let q = |f: f64| if ls.is_empty() { 0.0 } else { ls[((ls.len() - 1) as f64 * f) as usize] };
    println!(
        "[{:5.1} s] {} locks kept of {} traced (min {} rows); {} roots, {} split off a parent; length median {:.3}, p90 {:.3}, max {:.3}; visible {:.1}% of card cells ({} cells)",
        t0.elapsed().as_secs_f64(), kept.len(), locks.len(), min_rows,
        out_locks.iter().filter(|l| l["parent"].is_null()).count(), out_locks.iter().filter(|l| !l["parent"].is_null()).count(),
        q(0.5), q(0.9), q(1.0), 100.0 * cells_vis as f64 / cells_in.max(1) as f64, cells_vis
    );
    println!("wrote {} and visible.bin", out.join("locks.json").display());
    Ok(())
}
